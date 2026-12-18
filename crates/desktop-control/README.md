# Desktop control transport

Изолированный Rust workspace, **MIT OR Apache-2.0**, без внешних dependencies.
Root protocol, Windows host, APK и рабочие приложения этим crate не меняются.
Это библиотека ввода для будущего adapter, а не готовая виртуальная клавиатура.

## API и граница исполнения

`ControlServer::bind(ServerConfig)` допускает только loopback; default через
`ServerConfig::loopback(token)` — `127.0.0.1:28283`. Затем `run(backend, stop,
observer)` выполняется в **отдельном worker**, не в XR/render callback. Один
клиент обслуживается последовательно. Observer не должен блокировать или
паниковать. Нет CLI, автоматического старта server и скрытых input threads.

`InputBackend` можно подменить fake backend. `WindowsBackend::default()` ничего
не вызывает в ОС: SendInput достигается только при явном обработанном input.
`PressedState` хранит только подтверждённые backend-ом remote down-состояния.
Unowned key/button-up игнорируется, generic Shift/Ctrl/Alt канонизируются в
левые модификаторы; повторный key-down допускает autorepeat. До 32 held keys и
5 mouse buttons. `ReleaseAll`, disconnect, ошибочный packet, rate limit, idle
timeout и штатный stop запускают release в обратном порядке нажатия.

Все release attempts выполняются даже при ошибке одного из них. Если cleanup
не удался, `run` возвращает `RunError::Cleanup` с оставшимися inputs и перестаёт
принимать клиентов. Этот отказ нужно показать пользователю; нельзя молча
перезапустить новый session. Принудительное завершение процесса не позволяет
гарантировать cleanup. Общего сброса keyboard state нет: release ограничен
принятыми remote inputs. Физическое удержание той же клавиши может влиять на
результат, как и при обычном SendInput.

## Wire v1

TCP сам по себе не шифруется. На этом этапе LAN bind отклоняется; для Quest
планируется отдельный control endpoint через существующий ADB tunnel. Token
совместим по формату с video: ровно 64 ASCII hex символа → 32 bytes. Не хранить
его в source/логах; `ServerConfig::Debug` выводит `[redacted]`.

Handshake ровно **40 B**: ASCII `OSXC0001` + raw token 32 B. Это отдельный magic
от `OSXR0001`/`OSXR0002`; все secret bytes сравниваются до ветвления. Token не
передаётся в response. Никакой input/backend access не происходит до auth.
Первый response с sequence=0 и status=0 означает auth + backend access ready.
При отказе access вместо него возвращается status=5/6.

Command всегда **24 B**, integers big-endian:

| Offset | Поле |
|---|---|
| 0..4 | ASCII `OSC1` |
| 4..12 | u64 sequence, первый 1, затем строго +1 без wrap |
| 12 | u8 kind |
| 13 | flags, только 0 |
| 14..16 | reserved, только 0 |
| 16..20 | u32 A |
| 20..24 | u32 B |

| Kind | Event | A | B |
|---|---|---|---|
| 0 | Heartbeat | 0 | 0 |
| 1 | Move | U Q16, 0..65535 | V Q16, 0..65535 |
| 2 | Mouse button | Left=0, Right=1, Middle=2, X1=3, X2=4 | down=1 / up=0 |
| 3 | Wheel | vertical=0 / horizontal=1 | signed i32 bits, nonzero -1200..1200 |
| 4 | Keyboard key | allowlisted Windows VK | down=1 / up=0 |
| 5 | ReleaseAll | 0 | 0 |
| 6 | Literal Unicode scalar | code point, ≤0x10FFFF | 0 |

Wire UV имеет **top-left** origin: U вправо, V вниз. Spatial bottom-left UV
преобразуется один раз: `v_wire = 1 - v_spatial`. Float API отклоняет NaN/Inf и
выход за 0..1, затем округляет к Q16. Unicode отклоняет NUL, surrogate code
points, C0/C1 control characters и out-of-range. Enter/Tab/Backspace передаются
через VK, не через literal text. Emoji/supplementary scalar кодируется двумя
UTF-16 units. Unicode не создаёт persistent held state.

VK allowlist: Backspace/Tab/Enter, Shift/Ctrl/Alt, Pause/Caps/Escape,
Space/navigation/PrintScreen/Insert/Delete, 0–9/A–Z, Win/Apps, numpad,
F1–F24, Num/Scroll Lock, left/right modifiers и standard OEM punctuation.
VK_PACKET, VK_PROCESSKEY, произвольные scan codes и текстовые команды отсутствуют.
Тип VK_RETURN не различает main/numpad Enter. Ввод shell/process/file/clipboard
операций в протоколе отсутствует; обычные key events сохраняют семантику
активного приложения и физически удерживаемых пользователем modifiers.

Response/ACK также **24 B**:

| Offset | Поле |
|---|---|
| 0..4 | ASCII `OSCA` |
| 4..12 | u64 command sequence, 0 для auth/неразобранного packet |
| 12..14 | u16 status |
| 14..16 | reserved=0 |
| 16..20 | u32 detail: OS error bits, 0 если неизвестен/не применим |
| 20..24 | reserved=0 |

Status: OK=0, AuthRejected=1, Malformed=2, Sequence=3, RateLimited=4,
BackendDenied=5, BackendFailure=6, IdleTimeout=7, Stopping=8, CleanupFailed=9.
После обычного command success возвращается ACK. Клиент обязан постоянно
вычитывать ACK, иначе bounded write завершит session. Error response — best
effort: при уже закрытом socket он может не дойти. Backend/transport errors также
поступают observer; inputs/набранный текст crate не логирует.

Auth timeout 2 s; idle/неполный packet — 3 s от начала чтения полного command,
побайтовая передача deadline не продлевает. Во время удержания нужен Heartbeat
чаще 3 s, рекомендуется раз в 500 ms. Write deadline — 250 ms на полный ACK.
Token bucket: 1000 commands/s, burst 128; Heartbeat тоже учитывается. Никакой
unbounded compressed/input/event queue нет. WSAPoll ждёт readiness без активного
вращения; stop проверяется максимум через 100 ms ожидания socket.

## Windows backend

Default `CaptureTarget::Primary` соответствует текущему primary desktop capture.
Есть явные VirtualDesktop/Rectangle modes. Метрики запрашиваются в physical
pixels под временным per-monitor DPI context только input worker; прежний
thread DPI context восстанавливается. Primary/capture UV преобразуется в
0..65535 по всему virtual desktop, включая отрицательные origins и secondary
monitors. SendInput использует ABSOLUTE | VIRTUALDESK.

Перед input проверяются visible window station и совпадение worker desktop с
input desktop. Нет SwitchDesktop, SetProcessWindowStation, elevation, UAC bypass
или password automation. Secure/locked desktop/access failures возвращаются
явно. Zero/partial SendInput — failure; Windows не позволяет надёжно отличить
UIPI как причину, поэтому она не объявляется доказанной.

Literal Unicode передаётся одним SendInput batch: down/up для каждого UTF-16
unit, без clipboard и без layout conversion. При partial insertion выполняется
immediate best-effort key-up cleanup; его отказ сообщается backend error.
Реальная обработка Unicode/shortcut зависит от foreground application.

Публичные источники: [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput),
[MOUSEINPUT](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mouseinput),
[KEYBDINPUT](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-keybdinput),
[OpenInputDesktop](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-openinputdesktop).

## Проверки и статус

Unit tests используют только parsing, fake backend, pure state/geometry/rate
logic и построение INPUT/UTF-16 structs. Они **не вызывают SendInput**, не
запускают server, не нажимают клавиши в приложениях и не меняют настройки.
Проверены Windows GNU test/release compilation; runtime input, layout, русский
текст, multi-monitor/DPI и reconnect cleanup на настоящем desktop ещё не
проверялись. Android pointer/keyboard UI и host wiring остаются root integration.
Этот crate не означает готовность typing/control в текущем APK.

Сборка отдельная от root workspace:

```text
cargo test --locked --manifest-path crates/desktop-control/Cargo.toml --target x86_64-pc-windows-gnu
cargo build --locked --release --manifest-path crates/desktop-control/Cargo.toml --target x86_64-pc-windows-gnu
```

Перед Cargo локальный build caller задаёт CARGO_HOME/RUSTUP_HOME/linker из
`.local/toolchain.json`, CARGO_TARGET_DIR внутри workRoot. Crate не устанавливает
toolchains, не меняет PATH/registry и ничего не запускает при сборке.
