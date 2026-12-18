// SPDX-License-Identifier: MIT OR Apache-2.0
//! Primary-monitor GDI capture. All GDI objects stay on the creating thread.
use std::{ffi::c_void, io, mem::size_of, ptr, slice, sync::atomic::Ordering};

type Handle = *mut c_void;
#[repr(C)]
struct BitmapInfoHeader {
    size:u32, width:i32, height:i32, planes:u16, bit_count:u16, compression:u32,
    size_image:u32, x_pixels_per_meter:i32, y_pixels_per_meter:i32, colors_used:u32, colors_important:u32,
}
#[repr(C)]
struct BitmapInfo { header: BitmapInfoHeader, colors:[u32;1] }

#[link(name="user32")]
unsafe extern "system" {
    fn SetProcessDPIAware() -> i32;
    fn GetSystemMetrics(index:i32) -> i32;
    fn GetDC(window:Handle) -> Handle;
    fn ReleaseDC(window:Handle, dc:Handle) -> i32;
}
#[link(name="gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc:Handle) -> Handle;
    fn DeleteDC(dc:Handle) -> i32;
    fn CreateDIBSection(dc:Handle, info:*const BitmapInfo, usage:u32, bits:*mut *mut c_void, section:Handle, offset:u32) -> Handle;
    fn SelectObject(dc:Handle, object:Handle) -> Handle;
    fn DeleteObject(object:Handle) -> i32;
    fn SetStretchBltMode(dc:Handle, mode:i32) -> i32;
    fn SetBrushOrgEx(dc:Handle, x:i32, y:i32, old:*mut c_void) -> i32;
    fn StretchBlt(destination:Handle, x:i32, y:i32, width:i32, height:i32,
        source:Handle, sx:i32, sy:i32, source_width:i32, source_height:i32, operation:u32) -> i32;
    fn GdiFlush() -> i32;
}
#[link(name="kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler:Option<unsafe extern "system" fn(u32)->i32>, add:i32) -> i32;
}

unsafe extern "system" fn console_handler(signal:u32) -> i32 {
    if signal == 0 || signal == 1 { super::INTERRUPTED.store(true,Ordering::Relaxed); 1 } else { 0 }
}

pub fn install_interrupt_handler() -> io::Result<()> {
    // SAFETY: The process-lifetime callback only stores to a static atomic.
    if unsafe { SetConsoleCtrlHandler(Some(console_handler),1) } == 0 { return Err(io::Error::last_os_error()); }
    Ok(())
}

/// Dimensions only: the H264 path uses DXGI in FFmpeg and never creates a GDI capture DC.
pub fn primary_dimensions() -> io::Result<(u32, u32)> {
    // SAFETY: System-metric calls take scalar constants and do not alter cursor state.
    unsafe {
        SetProcessDPIAware();
        let (width, height) = (GetSystemMetrics(0), GetSystemMetrics(1));
        if width <= 0 || height <= 0 { return Err(io::Error::other("primary monitor has no capture area")); }
        Ok((width as u32, height as u32))
    }
}

pub fn single_monitor_has_size(size: (u32, u32)) -> bool {
    // Called from a per-monitor DPI aware input worker or the capture setup.
    unsafe { GetSystemMetrics(80) == 1 && (GetSystemMetrics(0), GetSystemMetrics(1)) == (size.0 as i32, size.1 as i32) }
}

pub struct DesktopCapture {
    screen:Handle, dc:Handle, bitmap:Handle, previous:Handle, bits:*mut u8,
    source_width:i32, source_height:i32,
    pub width:u32, pub height:u32, rgb:Vec<u8>,
}

impl DesktopCapture {
    pub fn new(max_width:u32,max_height:u32) -> io::Result<Self> {
        // SAFETY: Win32 calls use valid null desktop handles and correctly sized C structs.
        unsafe {
            // Before querying screen dimensions, prevent DPI virtualization of capture coordinates.
            SetProcessDPIAware();
            let source_width=GetSystemMetrics(0);
            let source_height=GetSystemMetrics(1);
            if source_width<=0 || source_height<=0 { return Err(io::Error::other("primary monitor has no capture area")); }
            let scale=(max_width as f64/source_width as f64).min(max_height as f64/source_height as f64).min(1.0);
            let width=((source_width as f64*scale).round() as u32).max(1);
            let height=((source_height as f64*scale).round() as u32).max(1);
            let mut result=Self {screen:ptr::null_mut(),dc:ptr::null_mut(),bitmap:ptr::null_mut(),previous:ptr::null_mut(),
                bits:ptr::null_mut(),source_width,source_height,width,height,rgb:vec![0;width as usize*height as usize*3]};
            result.screen=GetDC(ptr::null_mut());
            if result.screen.is_null(){return Err(io::Error::last_os_error());}
            result.dc=CreateCompatibleDC(result.screen);
            if result.dc.is_null(){return Err(io::Error::last_os_error());}
            let info=BitmapInfo {header:BitmapInfoHeader {size:size_of::<BitmapInfoHeader>() as u32,width:width as i32,
                height:-(height as i32),planes:1,bit_count:32,compression:0,size_image:0,
                x_pixels_per_meter:0,y_pixels_per_meter:0,colors_used:0,colors_important:0},colors:[0]};
            let mut bits=ptr::null_mut();
            result.bitmap=CreateDIBSection(result.screen,&info,0,&mut bits,ptr::null_mut(),0);
            if result.bitmap.is_null() || bits.is_null(){return Err(io::Error::last_os_error());}
            result.bits=bits.cast();
            result.previous=SelectObject(result.dc,result.bitmap);
            if result.previous.is_null() || result.previous as isize == -1 { result.previous=ptr::null_mut(); return Err(io::Error::last_os_error()); }
            if SetStretchBltMode(result.dc,4)==0 {return Err(io::Error::last_os_error());} // HALFTONE
            SetBrushOrgEx(result.dc,0,0,ptr::null_mut());
            Ok(result)
        }
    }

    pub fn capture_rgb(&mut self) -> io::Result<&[u8]> {
        // SAFETY: DIB capacity is width*height*4, top-down, with 32-bit-aligned rows.
        // GdiFlush completes the blit before any CPU reads. No other thread owns these handles.
        unsafe {
            if StretchBlt(self.dc,0,0,self.width as i32,self.height as i32,self.screen,0,0,
                self.source_width,self.source_height,0x00CC0020|0x40000000)==0 { return Err(io::Error::last_os_error()); }
            if GdiFlush()==0 {return Err(io::Error::last_os_error());}
            let pixels=slice::from_raw_parts(self.bits,self.width as usize*self.height as usize*4);
            for (bgra,rgb) in pixels.chunks_exact(4).zip(self.rgb.chunks_exact_mut(3)) {
                rgb.copy_from_slice(&[bgra[2],bgra[1],bgra[0]]);
            }
        }
        Ok(&self.rgb)
    }
}

impl Drop for DesktopCapture {
    fn drop(&mut self) {
        // SAFETY: Restore the selected bitmap before deleting it and its DC.
        unsafe {
            if !self.previous.is_null(){SelectObject(self.dc,self.previous);}
            if !self.bitmap.is_null(){DeleteObject(self.bitmap);}
            if !self.dc.is_null(){DeleteDC(self.dc);}
            if !self.screen.is_null(){ReleaseDC(ptr::null_mut(),self.screen);}
        }
    }
}
