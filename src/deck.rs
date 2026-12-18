// SPDX-License-Identifier: MIT OR Apache-2.0
//! Spatial terminal artwork in panel coordinates. Selection rectangles are
//! shared with the input model. Only state changes retessellate the panel.
use crate::game_menu::{Button, DisplayState, GameAction, GameMenu, GameState, Page, ScreenEdit, WIDTH, HEIGHT, PIN_LENGTH};
use crate::lan::State;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

/// One clock for both eyes. Keep the desktop quad and every hit box fixed.
/// On a new connection, a short strip explains how to reopen the terminal.
/// It disappears on the first interaction and never runs during gameplay.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    #[default]
    Hidden,
    Page(Page),
    Keyboard,
    Welcome,
    Hud,
}

#[derive(Default)]
pub struct Motion {
    surface: Surface,
    linked: bool,
    welcome: Option<Instant>,
    opened: Option<Instant>,
    selection: Option<Instant>,
    status: Option<(State, GameState)>,
    changed: Option<Instant>,
    pub phase: [f32; 4],
}

impl Motion {
    pub fn update(&mut self, now: Instant, menu: Option<&GameMenu>, keyboard: bool,
                  desktop: Option<DisplayState>, selected: bool, reduced: bool) -> Surface {
        let linked = desktop.is_some();
        if linked && !self.linked {
            self.welcome = Some(now);
        }
        self.linked = linked;
        if !linked || menu.is_some() || keyboard || selected
            || self.welcome.is_some_and(|start| now.saturating_duration_since(start) >= Duration::from_secs(3))
        {
            self.welcome = None;
        }
        let surface = if let Some(menu) = menu { Surface::Page(menu.page) }
            else if keyboard { Surface::Keyboard }
            else if desktop.is_some_and(|state| state.hud) { Surface::Hud }
            else if self.welcome.is_some() { Surface::Welcome }
            else { Surface::Hidden };
        let status = menu.map(|menu| (menu.network.state, menu.state()));
        if surface != self.surface {
            self.surface = surface;
            self.opened = Some(now);
            self.selection = None;
            self.changed = None;
        } else if self.status != status {
            self.changed = Some(now);
        }
        self.status = status;
        if selected { self.selection = Some(now); }
        let progress = |start: Option<Instant>, seconds: f32| start.map_or(1.0, |time| {
            (now.saturating_duration_since(time).as_secs_f32() / seconds).min(1.0)
        });
        self.phase = if reduced || surface == Surface::Hidden {
            [1., 0., 0., 1.]
        } else {
            let alpha = if surface == Surface::Welcome {
                (1.0 - progress(self.welcome, 3.0)).mul_add(12.0, 0.0).min(1.0)
            } else { 1.0 };
            [progress(self.opened, 0.24), 1.0 - progress(self.selection, 0.14),
             1.0 - progress(self.changed, 0.32), alpha]
        };
        surface
    }
}

pub type Color = [f32; 4];
pub type Point = [f32; 2];
pub type Rect = [f32; 4];
const INK: Color = [0.003, 0.010, 0.019, 0.97];
const NAV: Color = [0.007, 0.021, 0.036, 0.98];
const TILE: Color = [0.013, 0.039, 0.065, 0.99];
const TAKEN: Color = [0.020, 0.115, 0.173, 1.0];
const BORDER: Color = [0.032, 0.126, 0.176, 1.0];
const LIGHT: Color = [0.11, 0.73, 1.0, 1.0];
const MINT: Color = [0.14, 0.84, 0.57, 1.0];
const WHITE: Color = [0.82, 0.95, 1.0, 1.0];
const TEXT: Color = [0.46, 0.66, 0.76, 1.0];
const DIM: Color = [0.25, 0.38, 0.46, 1.0];
const AMBER: Color = [1.0, 0.53, 0.15, 1.0];

pub trait Canvas {
    fn face(&mut self, corners: [Point; 4], color: Color, key: i32);
    fn label(&mut self, rect: Rect, text: &str, size: f32, align: f32, color: Color);

    fn block(&mut self, [x, y, w, h]: Rect, color: Color, key: i32) {
        self.face([[x, y], [x, y + h], [x + w, y + h], [x + w, y]], color, key);
    }

    fn line(&mut self, [a, b]: Point, [c, d]: Point, width: f32, color: Color) {
        let scale = 0.5 * width / (a - c).hypot(b - d).max(0.01);
        let x = (b - d) * scale;
        let y = (c - a) * scale;
        self.face([[a+x,b+y],[c+x,d+y],[c-x,d-y],[a-x,b-y]], color, -1);
    }

    fn path(&mut self, points: &[Point], width: f32, color: Color) {
        for segment in points.windows(2) { self.line(segment[0], segment[1], width, color); }
    }

    fn arc(&mut self, [x, y]: Point, r: f32, start: f32, end: f32, width: f32, color: Color) {
        let steps = ((end - start).abs() * 48.0).ceil() as usize;
        let point = |i: usize, delta: f32| {
            let angle = TAU * (start + (end - start) * i as f32 / steps as f32);
            [x + angle.cos() * (r + delta), y + angle.sin() * (r + delta)]
        };
        for i in 0..steps {
            self.face([point(i, 0.), point(i + 1, 0.), point(i + 1, -width), point(i, -width)], color, -1);
        }
    }

    fn bevel(&mut self, [x, y, w, h]: Rect, cut: f32, color: Color, key: i32) {
        self.face([[x, y], [x, y + cut], [x + w, y + cut], [x + w - cut, y]], color, key);
        self.block([x, y + cut, w, h - 2. * cut], color, key);
        self.face([[x, y + h - cut], [x + cut, y + h], [x + w, y + h], [x + w, y + h - cut]], color, key);
    }

    fn button(&mut self, [x,y,w,h]: Rect, key: i32, active: bool, enabled: bool) {
        let (edge, fill) = match (active, enabled) {
            (_, false) => (NAV, NAV),
            (true, _) => (LIGHT, TAKEN),
            _ => (BORDER, TILE),
        };
        self.bevel([x,y,w,h], 12., edge, key);
        self.bevel([x+2.,y+2.,w-4.,h-4.], 11., fill, key);
    }
}

fn brand(c: &mut impl Canvas) {
    c.face([[39., 27.], [29., 69.], [42., 69.], [52., 27.]], LIGHT, -1);
    c.face([[52., 27.], [48., 43.], [68., 69.], [72., 53.]], WHITE, -1);
    c.face([[78., 27.], [68., 69.], [81., 69.], [91., 27.]], LIGHT, -1);
    c.label([113., 16., 340., 64.], "NERVEFRAME", 39., 0., WHITE);
}

/// Independent vector symbols, reusing one atlas and one draw for the panel.
fn nav_icon(c: &mut impl Canvas, page: Page, x: f32, y: f32, color: Color) {
    match page {
        Page::Hosts => {
            c.path(&[[x-17.,y-13.],[x+17.,y-13.],[x+17.,y+8.],[x-17.,y+8.],[x-17.,y-13.]], 3., color);
            c.line([x,y+8.],[x,y+16.],3.,color);
            c.line([x-9.,y+16.],[x+9.,y+16.],3.,color);
        }
        Page::Games => {
            c.path(&[[x-11.,y-12.],[x+11.,y-12.],[x+17.,y-5.],[x+20.,y+12.],[x+13.,y+13.],
                [x+6.,y+5.],[x-6.,y+5.],[x-13.,y+13.],[x-20.,y+12.],[x-17.,y-5.],[x-11.,y-12.]],3.,color);
            c.line([x-13.,y-3.],[x-3.,y-3.],3.,color);
            c.line([x-8.,y-8.],[x-8.,y+2.],3.,color);
            c.block([x+5.,y-3.,4.,4.],color,-1);
            c.block([x+10.,y-8.,4.,4.],color,-1);
        }
        Page::Display => {
            c.path(&[[x-17.,y-10.],[x+17.,y-15.],[x+17.,y+15.],[x-17.,y+10.],[x-17.,y-10.]],3.,color);
            c.line([x-9.,y-4.],[x+8.,y-7.],3.,color);
        }
        Page::System => {
            for (dy,dx) in [(-11.,7.), (0.,-7.), (11.,4.)] {
                c.line([x-17.,y+dy],[x+17.,y+dy],2.7,color);
                c.block([x+dx-3.,y+dy-4.,6.,8.],color,-1);
            }
        }
        _ => {}
    }
}

fn headset(c: &mut impl Canvas, x: f32, y: f32, scale: f32, tint: Color) {
    let point = |(dx,dy): (f32,f32)| [x + dx*scale, y + dy*scale];
    for points in [
        &[(-68.,-25.),(-50.,-39.),(50.,-39.),(68.,-25.),(75.,17.),(61.,34.),(22.,34.),(9.,19.),(-9.,19.),(-22.,34.),(-61.,34.),(-75.,17.),(-68.,-25.)][..],
        &[(-64.,-30.),(-43.,-55.),(43.,-55.),(64.,-30.)][..],
        &[(-49.,5.),(-41.,-10.),(-14.,-10.)][..],
        &[(14.,-10.),(41.,-10.),(49.,5.)][..],
    ] {
        for pair in points.windows(2) { c.line(point(pair[0]),point(pair[1]),4. * scale,tint); }
    }
}

fn orbit(c: &mut impl Canvas, x: f32, y: f32) {
    for (r, a, b, weight, tint) in [
        (131.,0.,1.,2.,BORDER), (116.,0.06,0.27,4.,LIGHT), (116.,0.30,0.80,3.,BORDER),
        (116.,0.84,1.02,3.,BORDER), (95.,-0.18,0.28,1.8,BORDER), (95.,0.4,0.77,2.,BORDER),
    ] { c.arc([x,y],r,a,b,weight,tint); }
    for i in 0..40 {
        let (dy,dx)=(TAU*i as f32/40.).sin_cos();
        c.line([x+dx*139.,y+dy*139.],[x+dx*146.,y+dy*146.],2.0,if i%5==0 { LIGHT } else { BORDER });
    }
    headset(c,x,y+7.,0.90,LIGHT);
}

fn heading(c: &mut impl Canvas, text: &str) {
    c.label([336.,111.,815.,72.],text,42.,0.,WHITE);
}

fn display_name(name: &str) -> String {
    name.chars().filter(|ch| !ch.is_control()).take(26).collect()
}

fn state_text(menu: &GameMenu) -> (&'static str, Color) {
    if menu.display.video.is_some() && !(matches!(menu.page, Page::Hosts | Page::Pair(_))
        && matches!(menu.network.state, State::Rejected | State::Pairing)) {
        return ("Рабочий стол подключён", MINT);
    }
    match menu.network.state {
        State::Pairing => ("Проверяем код", LIGHT),
        State::Connecting => ("Связь с ПК", LIGHT),
        State::Connected => ("Ожидание изображения", LIGHT),
        State::Rejected => ("Сопряжение не удалось", AMBER),
        State::Offline => ("Нет связи с ПК", AMBER),
        State::Idle if menu.network.hosts.is_empty() => ("Поиск в локальной сети", LIGHT),
        State::Idle => ("Выберите компьютер", TEXT),
    }
}

fn games_status(state: GameState) -> (&'static str, &'static str, Color) {
    match state {
        GameState::NoLink | GameState::Unavailable => ("The Lab недоступна", "Включите запуск игр в Host", AMBER),
        GameState::Checking => ("Проверка библиотеки", "Ждём ответ от ПК", TEXT),
        GameState::Ready => ("The Lab готова", "Для возврата удерживайте оба стика", MINT),
        GameState::SteamMissing => ("Steam не найден", "Откройте Steam на ПК", AMBER),
        GameState::SteamVrMissing => ("SteamVR не найден", "Установите SteamVR на ПК", AMBER),
        GameState::TheLabMissing => ("The Lab не установлена", "Добавьте игру в Steam", AMBER),
        GameState::Sending => ("Запрос отправлен", "Ждём ответ от ПК", LIGHT),
        GameState::Queued => ("Запускаем PCVR", "Подключаемся к SteamVR", MINT),
        GameState::LaunchFailed => ("Ошибка запуска", "Проверьте Steam на ПК", AMBER),
        GameState::Busy => ("Запуск уже выполняется", "Повторите позже", TEXT),
        GameState::Unknown => ("Ответ потерян", "Сначала проверьте Steam на ПК", AMBER),
    }
}

pub fn telemetry(display: crate::game_menu::DisplayState) -> String {
    let Some((w,h)) = display.video else { return "Рабочий стол не подключён".into(); };
    let mut line = format!("{}  ·  {w} x {h}",display.codec);
    if let Some(rate) = display.stats.latches_per_sec { line.push_str(&format!("  ·  {rate} обновл./с")); }
    if let Some(t) = display.stats.frame_p95_tenths_ms { line.push_str(&format!("  ·  XR p95  {}.{} мс", t/10, t%10)); }
    line
}

pub fn render(c: &mut impl Canvas, menu: &GameMenu) {
    c.bevel([0.,0.,WIDTH,HEIGHT],32.,BORDER,-1);
    c.bevel([2.,2.,WIDTH-4.,HEIGHT-4.],31.,INK,-1);
    c.bevel([4.,99.,299.,HEIGHT-103.],29.,NAV,-1);
    c.block([303.,99.,2.,HEIGHT-103.],BORDER,-1);
    c.block([2.,96.,WIDTH-4.,2.],BORDER,-1);
    c.block([0.,0.,268.,4.],LIGHT,-1);
    c.block([WIDTH-169.,HEIGHT-4.,169.,4.],LIGHT,-1);
    brand(c);
    let (state,tint) = state_text(menu);
    c.label([548.,12.,566.,72.],state,27.,1.,tint);
    c.arc([1149.,48.],12.,0.,1.,3.,tint);
    c.arc([1149.,48.],6.,0.,1.,6.,tint);
    match menu.page {
        Page::Hosts => {
            heading(c,"Компьютеры");
            if menu.network.hosts.is_empty() {
                orbit(c,970.,349.);
                c.label([336.,219.,448.,74.],"Поиск компьютера",37.,0.,LIGHT);
                c.label([336.,306.,458.,53.],"Откройте NERVEFRAME Host",28.,0.,WHITE);
                c.label([336.,360.,452.,53.],"и запустите сеанс по сети.",28.,0.,WHITE);
                c.label([336.,423.,449.,52.],"ПК и Quest должны быть в одной сети.",26.,0.,TEXT);
            } else if menu.network.state == State::Rejected {
                c.label([670.,116.,488.,60.],"Получите новый код на ПК",26.,1.,AMBER);
            } else if menu.network.state == State::Offline {
                c.label([670.,116.,488.,60.],"Проверьте сеть и сеанс Host",26.,1.,AMBER);
            } else if menu.network.selected.is_none() {
                c.label([336.,527.,567.,66.],"Правый луч и триггер или щипок.",26.,0.,TEXT);
            }
        }
        Page::Pair(id) => {
            heading(c, "Код подключения");
            if let Some(host) = menu.network.hosts.iter().find(|h| h.id == id) {
                c.label([336.,205.,390.,60.], &display_name(&host.name),32.,0.,LIGHT);
            }
            c.label([336.,270.,386.,50.],"На ПК нажмите «Показать код»",28.,0.,WHITE);
            c.label([336.,318.,386.,46.],"Введите 8 цифр и нажмите →",25.,0.,TEXT);
            for digit in 0..PIN_LENGTH {
                let x = 340. + digit as f32 * 46. + if digit >= 4 { 15. } else { 0. };
                c.bevel([x,380.,35.,54.],5.,TILE,-1);
                if digit < menu.code_len() {
                    c.arc([x+17.5,406.],7.,0.,1.,7.,WHITE);
                } else if digit == menu.code_len() {
                    c.block([x,431.,35.,3.],LIGHT,-1);
                }
            }
        }
        Page::Forget(id) => {
            heading(c,"Забыть этот ПК?");
            if let Some(host) = menu.network.hosts.iter().find(|h| h.id == id) {
                c.label([336.,206.,816.,72.], &display_name(&host.name),36.,0.,LIGHT);
            }
            c.label([336.,287.,816.,60.],"Для нового подключения потребуется код с ПК.",29.,0.,TEXT);
            c.label([336.,344.,816.,48.],"Чтобы отозвать доступ на ПК, откройте Host.",25.,0.,TEXT);
        }
        Page::Games => {
            heading(c,"Игры");
            let (title, help, color) = games_status(menu.state());
            c.label([336.,482.,502.,60.],title,32.,0.,color);
            c.label([336.,541.,508.,52.],help,26.,0.,TEXT);
        }
        Page::Display => {
            heading(c,"Рабочее пространство");
            let hint = if menu.display.video.is_some() {
                format!("Масштаб {}%    ·    Шаг расстояния 20 см", menu.display.scale_percent)
            } else { "Подключите ПК для настройки экрана".to_string() };
            c.label([336.,552.,810.,66.],&hint,27.,0.,TEXT);
        }
        Page::System => {
            heading(c,"Интерфейс");
            c.label([336.,508.,823.,52.],"Рабочий стол",26.,0.,LIGHT);
            c.label([336.,562.,823.,60.],&telemetry(menu.display),29.,0.,WHITE);
        }
    }
    for (index, button) in menu.buttons.iter().enumerate() { draw_button(c,menu,button,index as i32); }
}

fn draw_button(c: &mut impl Canvas, menu: &GameMenu, button: &Button, key: i32) {
    use GameAction::*;
    let [x,y,w,h] = button.rect;
    let mid = y + h * 0.5;
    let tint = if button.enabled { WHITE } else { DIM };
    match button.action {
        Show(page) if x < 300. => {
            let active = page == menu.page || (page == Page::Hosts && matches!(menu.page, Page::Pair(_) | Page::Forget(_)));
            let caption = match page {
                Page::Hosts => "Компьютеры",
                Page::Games => "Игры",
                Page::Display => "Экран",
                Page::System => "Система",
                _ => return,
            };
            c.bevel(button.rect, 11., if active { TAKEN } else { NAV }, key);
            let ink = if active { LIGHT } else { tint };
            if active { c.block([x,y,4.,h-11.],LIGHT,-1); }
            nav_icon(c,page,x+36.,mid,ink);
            c.label([x+70.,y,w-79.,h],caption,28.,0.,ink);
        }
        Select(id) | Show(Page::Pair(id)) => {
            let Some(host) = menu.network.hosts.iter().find(|h| h.id == id) else { return };
            let current = menu.network.selected == Some(id);
            c.button(button.rect,key,current,button.enabled);
            nav_icon(c,Page::Hosts,x+45.,mid,tint);
            c.label([x+89.,y,w-397.,h], &display_name(&host.name),31.,0.,tint);
            let hint = if current && menu.display.video.is_some() { "Подключён" }
                else if host.trusted { "Подключить" } else { "Ввести код" };
            c.label([x+w-275.,y,236.,h],hint,27.,1.,if button.enabled { LIGHT } else { DIM });
        }
        LaunchTheLab | EnterPcvr if x >= 300. => {
            let pcvr = button.action == EnterPcvr;
            c.button(button.rect,key,pcvr,button.enabled);
            let icon = if button.enabled { LIGHT } else { DIM };
            let cx = x + w * 0.5;
            if pcvr { headset(c,cx,y+68.,0.84,icon); }
            else {
                let cy = y+63.;
                c.path(&[[cx-40.,cy-19.],[cx,cy-42.],[cx+40.,cy-19.],[cx+40.,cy+19.],
                    [cx,cy+42.],[cx-40.,cy+19.],[cx-40.,cy-19.],[cx,cy+4.],[cx+40.,cy-19.]],3.5,icon);
                c.line([cx,cy+4.],[cx,cy+42.],3.5,icon);
            }
            c.label([x+15.,y+113.,w-30.,53.],if pcvr { "Войти в PCVR" } else { "The Lab" },34.,0.5,tint);
            c.label([x+15.,y+161.,w-30.,38.],if pcvr { "Открытый сеанс SteamVR" } else { "Запуск из Steam" },23.,0.5,TEXT);
        }
        Motion | Sound | Hud => {
            let (label,on) = match button.action {
                Motion => ("Меньше движения",menu.display.reduce_motion),
                Sound => ("Звук выбора",!menu.display.muted),
                _ => ("Статистика над экраном",menu.display.hud),
            };
            c.button(button.rect,key,false,true);
            c.label([x+32.,y,w-220.,h],label,30.,0.,WHITE);
            c.label([x+w-214.,y,85.,h],if on { "Вкл." } else { "Выкл." },24.,1.,if on { MINT } else { TEXT });
            c.bevel([x+w-104.,mid-19.,76.,38.],8.,if on { TAKEN } else { BORDER },-1);
            c.bevel([x+w-if on { 62. } else { 100. },mid-15.,30.,30.],6.,if on { MINT } else { TEXT },-1);
        }
        _ => {
            let active = match button.action {
                Room => menu.display.room,
                Display(ScreenEdit::Follow) => menu.display.follow,
                Submit(_) | EnterPcvr => true,
                _ => false,
            };
            let label = match button.action {
                Show(Page::Hosts) => "Отмена",
                Show(Page::Forget(_)) => "Забыть этот ПК",
                Forget => "Забыть на Quest",
                Close => "К рабочему столу",
                EnterPcvr => "Войти в PCVR",
                Refresh => "Обновить",
                PreviousHosts | Erase => "←", NextHosts | Submit(_) => "→",
                Room if active => "Комната включена",
                Room => "Показать комнату",
                Keyboard => "Клавиатура",
                Display(ScreenEdit::Recenter) => "Вернуть в центр",
                Display(ScreenEdit::Follow) if active => "Следует за головой",
                Display(ScreenEdit::Follow) => "Следовать за головой",
                Display(ScreenEdit::Nearer) => "Ближе",
                Display(ScreenEdit::Farther) => "Дальше",
                Display(ScreenEdit::Smaller) => "Меньше",
                Display(ScreenEdit::Larger) => "Больше",
                Digit(digit) => ["0","1","2","3","4","5","6","7","8","9"][digit as usize],
                _ => return,
            };
            c.button(button.rect,key,active,button.enabled);
            let size = if label.chars().count() == 1 { 41. } else { 29. };
            let text = if !button.enabled { DIM } else if button.action == Forget { AMBER } else if active { LIGHT } else { WHITE };
            c.label([x+18.,y,w-36.,h],label,size,0.5,text);
        }
    }
}
