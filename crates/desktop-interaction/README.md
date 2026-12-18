# Desktop interaction math

Изолированная Rust-библиотека пространственного размещения экрана OpenStreamXR. Это математический слой для будущего подключения к desktop quad; он **не подключён к APK** и не добавляет готовый UI, pointer rendering или управление компьютером. Root workspace, renderer и proven VBO path не меняются.

Зависимость: `glam = 0.34.2`, MIT OR Apache-2.0. Эта crate также MIT OR Apache-2.0, с отдельными workspace и Cargo.lock. Полные лицензии сохранены рядом.

## Координаты и API

- `RigidPose { position_m: Vec3, orientation: Quat }`: произвольная rigid world pose. Метры, right-handed XYZ; входной quaternion конечный, с ошибкой squared norm не более `0.0001`. Некорректный quaternion не исправляется автоматически; арифметические quaternion products нормализуются против накопления rounding error.
- Экран — local XY plane, центр в `world_pose.position_m`; local **+Z** — front normal. `ScreenSize` задаёт полные width/height в метрах. UV **(0,0) — нижний левый угол**, (1,1) — верхний правый: это соответствует текущему GLES VBO. Преобразование в top-left desktop pixel coordinates выполняется отдельно (`pixel_y` использует `1-v`).
- `ScreenPlacement::new(pose,size,bounds)` проверяет начальное состояние. Введённые bounds обязательны; product defaults не назначаются. `world_pose()`, `size()`, `mode()` и `is_grabbed()` дают состояние для renderer/UI.
- `begin_grab(controller)` запоминает `inverse(controller) * screen`, сохраняя world pose без snap. `update_grab(controller)` применяет `controller * stored_offset`; `release_grab()` оставляет конечную world pose. Один controller transform должен относиться к одному владельцу жеста; hand arbitration выполняет caller.
- `enable_head_follow(head)` запоминает текущий head-relative offset, не перемещая экран. Повторное enable идемпотентно. `update_head(head)` применяет offset. `disable_head_follow()` сохраняет последнюю world pose и не требует актуального head tracking.
- Начало grab явно выключает head follow, сохраняя текущую world pose; enable follow во время grab возвращает `GrabInProgress`. `set_world_pose` — явная установка world anchor с отменой обоих режимов.
- `resize(size)` ограничивает width/height независимо, возвращая применённый размер. `resize_uniform(scale)` ограничивает один общий factor, сохраняя aspect ratio. Оба метода оставляют pose и grab transform.
- `set_distance_from(head,distance)` ограничивает положительную запрошенную distance, перемещая экран вдоль текущего head-to-screen направления и сохраняя ориентацию. При совпадении позиций используется head-forward **−Z**. В head-follow обновляется offset относительно переданного актуального head; при grab команда отклоняется. Distance bounds относятся к этой явной команде: произвольные world/grab poses и физическое движение пользователя не clamp автоматически.
- `Ray::from_controller(pose)` использует controller-forward **−Z**. `ray_hit(ray)` / `controller_hit(pose)` возвращают `Result<Option<RayHit>, InteractionError>`. Hit содержит расстояние по единичному ray в метрах, world point и normalized UV. Backface, почти параллельные, behind-origin и outside rays не дают hit. Невалидные входы дают error. Граничный rounding UV до `1e-6` clamp к [0,1]; нулевые/практически нулевые distance не считаются hit.

Ошибки входов и невыразимые конечными float координатами вычисления не изменяют существующее состояние. В библиотеке нет сети, часов, окон, OpenXR lifecycle или GL-вызовов. Caller должен использовать согласованное reference space и сам обрабатывать потерю tracking: например, прекратить обновление grab/удержать последнюю pose, не подставляя identity вместо отсутствующего controller.

## Проверка и предел результата

`cargo test --manifest-path crates/desktop-interaction/Cargo.toml --locked` запускает host geometry tests: arbitrary-pose grab без snap, сохранение world pose после release, head-follow continuity, точные SBS-независимые plane/UV hit contracts, rotated screen/controller, backface/outside/invalid rays, aspect-preserving resize, distance limits и отсутствие мутаций при ошибках. Для локальной сборки использовать target directory под настроенным `workRoot`, как в остальных standalone экспериментах проекта; не создавать root target или machine paths в исходниках.

Эти tests подтверждают математические сценарии. Они не подтверждают headset integration, удобство жестов, читаемость будущего UI, полноту desktop controls или преимущество по задержке. Следующий этап — подключить model к quad pose/size и пользовательским input actions, сохранив существующую картинку, stereo/tracking и lifecycle; затем проверить на реальном Quest 3S.
