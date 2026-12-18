// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded streaming demux for the single-video Matroska produced by our FFmpeg graph.
//! Frame/key flags follow Matroska SimpleBlock/BlockGroup, not a presumed GOP schedule.
//! AV1 CodecPrivate is av1C: https://www.matroska.org/technical/codec_specs.html#v_av1
//! Preserve the entire av1C record for Android MediaCodec csd-0. Frame payloads remain OBUs.

use super::{MAX_PAYLOAD, VIDEO_MAX_HEIGHT, VIDEO_MAX_WIDTH, invalid};
use std::io::{self,Read};

const SEGMENT:u64=0x18538067;
const CLUSTER:u64=0x1f43b675;
const TRACK_ENTRY:u64=0xae;

pub(super) struct Av1Packet{pub bytes:Vec<u8>,pub keyframe:bool,pub config:Vec<u8>,pub width:u32,pub height:u32}
struct Master{id:u64,end:Option<u64>}
#[derive(Default)]
struct Track{number:u64,kind:u64,codec:Vec<u8>,private:Vec<u8>,width:u32,height:u32}

pub(super) struct Av1Demuxer<R>{
    source:R,position:u64,stack:Vec<Master>,track:Option<Track>,selected:Option<Track>,config:Vec<u8>,sequence:Vec<u8>,
}
impl<R:Read> Av1Demuxer<R>{
    pub fn new(source:R)->Self{Self{source,position:0,stack:Vec::new(),track:None,selected:None,config:Vec::new(),sequence:Vec::new()}}
    pub fn next_packet(&mut self)->io::Result<Option<Av1Packet>>{
        loop{
            self.close_finished()?;
            let Some((id,size))=self.header()? else{return Ok(None)};
            if matches!(id,CLUSTER|0x1654ae6b|0x1549a966|0x1c53bb6b|0x1254c367|0x114d9b74)
                && self.stack.last().is_some_and(|m|m.id==CLUSTER&&m.end.is_none()) {self.stack.pop();}
            if matches!(id,SEGMENT|CLUSTER|0x1549a966|0x1654ae6b|TRACK_ENTRY|0xe0){
                if self.stack.len()>=12{return Err(invalid("Matroska nesting exceeds bounds"));}
                if id==TRACK_ENTRY{if self.track.is_some(){return Err(invalid("nested Matroska TrackEntry"));}self.track=Some(Track::default());}
                let end=size.map(|n|self.position.checked_add(n).ok_or_else(||invalid("Matroska size overflow"))).transpose()?;
                if end.is_none()&&!matches!(id,SEGMENT|CLUSTER){return Err(invalid("unsupported unknown-sized Matroska element"));}
                if let (Some(parent),Some(child_end))=(self.stack.last().and_then(|m|m.end),end){if child_end>parent{return Err(invalid("Matroska child exceeds parent"));}}
                self.stack.push(Master{id,end});
                continue;
            }
            let size=size.ok_or_else(||invalid("unknown-sized Matroska leaf"))?;
            if let Some(end)=self.stack.last().and_then(|m|m.end){if self.position.checked_add(size).is_none_or(|p|p>end){return Err(invalid("Matroska leaf exceeds parent"));}}
            match id{
                0xd7|0x83|0xb0|0xba=>{
                    let data=self.payload(size,8)?;let value=uint(&data)?;
                    if let Some(track)=self.track.as_mut(){match id{0xd7=>track.number=value,0x83=>track.kind=value,0xb0=>track.width=u32::try_from(value).map_err(|_|invalid("Matroska width overflow"))?,0xba=>track.height=u32::try_from(value).map_err(|_|invalid("Matroska height overflow"))?,_=>{}}}
                }
                0x86|0x63a2=>{
                    let data=self.payload(size,64*1024)?;
                    if let Some(track)=self.track.as_mut(){if id==0x86{track.codec=data}else{track.private=data}}
                }
                0xa3=>{
                    let data=self.payload(size,MAX_PAYLOAD+16)?;
                    return self.block(&data,None).map(Some);
                }
                0xa0=>{
                    let data=self.payload(size,MAX_PAYLOAD+64*1024)?;
                    let (block,key)=block_group(&data)?;
                    return self.block(block,Some(key)).map(Some);
                }
                _=>self.skip(size)?,
            }
        }
    }
    fn close_finished(&mut self)->io::Result<()>{
        loop{
            let Some(last)=self.stack.last()else{return Ok(())};
            let Some(end)=last.end else{return Ok(())};
            if self.position<end{return Ok(())}if self.position>end{return Err(invalid("Matroska element exceeded its size"));}
            let id=self.stack.pop().unwrap().id;
            if id==TRACK_ENTRY{
                let track=self.track.take().ok_or_else(||invalid("missing Matroska track context"))?;
                if track.kind!=1{continue;}
                if self.selected.is_some(){return Err(invalid("multiple video tracks are unsupported"));}
                if track.codec!=b"V_AV1"||track.number==0{return Err(invalid("Matroska track is not AV1 video"));}
                if track.width==0||track.height==0||track.width>VIDEO_MAX_WIDTH||track.height>VIDEO_MAX_HEIGHT{return Err(invalid("AV1 track dimensions exceed bounds"));}
                if track.private.is_empty(){return Err(invalid("Matroska AV1 CodecPrivate is required for this video path"));}
                self.sequence=av1c_config(&track.private)?;
                self.config=track.private.clone();
                self.selected=Some(track);
            }
        }
    }
    fn block(&mut self,data:&[u8],group_key:Option<bool>)->io::Result<Av1Packet>{
        let (track_number,used)=slice_vint(data,false)?.ok_or_else(||invalid("missing Matroska block track"))?;
        if data.len()<used+3{return Err(invalid("truncated Matroska block"));}
        let flags=data[used+2];
        if flags&0x06!=0{return Err(invalid("laced video blocks are unsupported"));}
        let track=self.selected.as_ref().ok_or_else(||invalid("video block preceded AV1 track metadata"))?;
        if track_number!=track.number{return Err(invalid("unexpected video track number"));}
        let bytes=data[used+3..].to_vec();
        if bytes.is_empty()||bytes.len()>MAX_PAYLOAD{return Err(invalid("AV1 payload exceeds protocol bounds"));}
        let sequence=sequence_obus(&bytes)?;
        if !sequence.is_empty(){
            if self.sequence.is_empty(){
                self.sequence=sequence;
                if self.config.len()==4{self.config.extend_from_slice(&self.sequence);}
            }
            else if self.sequence!=sequence{return Err(invalid("AV1 sequence header changed inside one Matroska segment"));}
        }
        let keyframe=group_key.unwrap_or(flags&0x80!=0);
        if keyframe&&self.config.is_empty(){return Err(invalid("AV1 keyframe has no sequence configuration"));}
        Ok(Av1Packet{bytes,keyframe,config:self.config.clone(),width:track.width,height:track.height})
    }
    fn header(&mut self)->io::Result<Option<(u64,Option<u64>)>>{
        let Some(id)=self.vint(true)? else{return Ok(None)};
        let size=self.vint(false)?.ok_or_else(||invalid("truncated Matroska element size"))?;
        Ok(Some((id.0,if size.2{None}else{Some(size.0)})))
    }
    fn vint(&mut self,id:bool)->io::Result<Option<(u64,usize,bool)>>{
        let mut first=[0_u8];
        loop{match self.source.read(&mut first){Ok(0)=>return Ok(None),Ok(_)=>break,Err(e)if e.kind()==io::ErrorKind::Interrupted=>{},Err(e)=>return Err(e)}}
        self.position+=1;
        let length=first[0].leading_zeros() as usize+1;
        if first[0]==0||length>if id{4}else{8}{return Err(invalid("invalid EBML variable integer"));}
        let marker=1_u8<<(8-length);
        let mut value=u64::from(if id{first[0]}else{first[0]&!marker});
        let mut tail=[0_u8;7];self.read_exact(&mut tail[..length-1])?;
        for byte in &tail[..length-1]{value=(value<<8)|u64::from(*byte);}
        let unknown=!id&&value==((1_u64<<(7*length))-1);
        Ok(Some((value,length,unknown)))
    }
    fn read_exact(&mut self,data:&mut[u8])->io::Result<()>{self.source.read_exact(data)?;self.position=self.position.checked_add(data.len() as u64).ok_or_else(||invalid("Matroska offset overflow"))?;Ok(())}
    fn payload(&mut self,size:u64,max:usize)->io::Result<Vec<u8>>{
        let size=usize::try_from(size).map_err(|_|invalid("Matroska allocation overflow"))?;
        if size>max{return Err(invalid("Matroska element exceeds allocation bound"));}
        let mut bytes=vec![0;size];self.read_exact(&mut bytes)?;Ok(bytes)
    }
    fn skip(&mut self,mut size:u64)->io::Result<()>{
        let mut scratch=[0_u8;8192];while size>0{let count=size.min(scratch.len()as u64)as usize;self.read_exact(&mut scratch[..count])?;size-=count as u64;}Ok(())
    }
}

fn uint(bytes:&[u8])->io::Result<u64>{if bytes.is_empty()||bytes.len()>8{return Err(invalid("invalid EBML unsigned integer"));}Ok(bytes.iter().fold(0,|a,b|(a<<8)|u64::from(*b)))}
fn slice_vint(data:&[u8],id:bool)->io::Result<Option<(u64,usize)>>{
    let Some(&first)=data.first()else{return Ok(None)};let length=first.leading_zeros()as usize+1;
    if first==0||length>if id{4}else{8}||data.len()<length{return Err(invalid("truncated/invalid EBML integer"));}
    let marker=1_u8<<(8-length);let mut value=u64::from(if id{first}else{first&!marker});for byte in &data[1..length]{value=(value<<8)|u64::from(*byte);}Ok(Some((value,length)))
}
fn block_group(data:&[u8])->io::Result<(&[u8],bool)>{
    let mut at=0;let mut block=None;let mut referenced=false;
    while at<data.len(){
        let (id,n)=slice_vint(&data[at..],true)?.ok_or_else(||invalid("missing BlockGroup child"))?;at+=n;
        let (size,n)=slice_vint(&data[at..],false)?.ok_or_else(||invalid("missing BlockGroup size"))?;at+=n;
        let size=usize::try_from(size).map_err(|_|invalid("BlockGroup size overflow"))?;let end=at.checked_add(size).filter(|e|*e<=data.len()).ok_or_else(||invalid("truncated BlockGroup"))?;
        if id==0xa1{if block.is_some(){return Err(invalid("multiple blocks inside BlockGroup"));}block=Some(&data[at..end]);}if id==0xfb{referenced=true;}at=end;
    }
    Ok((block.ok_or_else(||invalid("BlockGroup contains no Block"))?,!referenced))
}

fn av1c_config(data:&[u8])->io::Result<Vec<u8>>{
    if data.is_empty(){return Ok(Vec::new());}
    if data.len()<4||data[0]!=0x81||data[3]&0xe0!=0{return Err(invalid("invalid AV1CodecConfigurationRecord"));}
    sequence_obus(&data[4..])
}
/// Low-overhead AV1 OBU framing; keyframe identification comes from Matroska.
fn sequence_obus(data:&[u8])->io::Result<Vec<u8>>{
    let mut at=0;let mut sequence=Vec::new();
    while at<data.len(){
        let start=at;let header=data[at];at+=1;
        if header&0x81!=0{return Err(invalid("invalid AV1 OBU header"));}
        let kind=(header>>3)&15;
        if header&4!=0{if at>=data.len(){return Err(invalid("truncated AV1 extension header"));}at+=1;}
        let size=if header&2!=0{
            let mut size=0_u64;let mut done=false;
            for shift in (0..56).step_by(7){let byte=*data.get(at).ok_or_else(||invalid("truncated AV1 OBU length"))?;at+=1;size|=u64::from(byte&0x7f)<<shift;if byte&0x80==0{done=true;break;}}
            if !done{return Err(invalid("AV1 OBU length exceeds bounds"));}usize::try_from(size).map_err(|_|invalid("AV1 OBU size overflow"))?
        }else{data.len()-at};
        let end=at.checked_add(size).filter(|end|*end<=data.len()).ok_or_else(||invalid("truncated AV1 OBU payload"))?;
        if kind==1{if !sequence.is_empty(){return Err(invalid("multiple AV1 sequence headers in one temporal unit"));}sequence.extend_from_slice(&data[start..end]);}
        at=end;
    }
    Ok(sequence)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn av1c_strips_record_header_and_rejects_invalid_obus(){
        let config=[0x81,0x0d,0x8c,0,0x0a,2,0x11,0x22];assert_eq!(av1c_config(&config).unwrap(),config[4..]);
        assert!(av1c_config(&[0x01,0,0,0]).is_err());assert!(sequence_obus(&[0x0a,5,1]).is_err());
    }
    #[test]fn simpleblock_keyflag_is_not_inferred_from_sequence(){
        let track=Track{number:1,kind:1,codec:b"V_AV1".to_vec(),private:Vec::new(),width:3440,height:1440};
        let mut demux=Av1Demuxer::new(&[][..]);demux.selected=Some(track);demux.config=vec![0x81,0,0,0,0x0a,1,1];demux.sequence=vec![0x0a,1,1];
        assert!(demux.block(&[0x81,0,0,0x80,0x32,1,1],None).unwrap().keyframe);
        assert!(!demux.block(&[0x81,0,1,0,0x32,1,1],None).unwrap().keyframe);
        assert!(demux.block(&[0x81,0,0,0x82,0x32,1,1],None).is_err());
    }
    #[test]fn block_group_reference_controls_keyflag(){
        let group=[0xa1,0x85,0x81,0,0,0,0x12];assert!(block_group(&group).unwrap().1);
        let referenced=[0xa1,0x85,0x81,0,0,0,0x12,0xfb,0x81,0];assert!(!block_group(&referenced).unwrap().1);
    }
}
