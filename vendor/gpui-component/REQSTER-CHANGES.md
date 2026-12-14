# Reqster changes to gpui-component 0.13.0

An untouched copy of gpui-component 0.13.0 (Apache 2.0 license, see
LICENSE-APACHE), except for the changes below.

The mouse cursor is the hand on everything that can be pressed:

- `src/button/button.rs`: every enabled button shows the hand (before, only
  link and text buttons did). This covers the X that closes dialogs, the X
  on notifications and the X that clears a field.
- `src/menu/menu_item.rs`: enabled menu items show the hand.

Text sizes follow Reqster's type scale (11, 12, 14 and 15 px) plus the
step chosen in Settings > Text size:

- `src/text_scale.rs` (new): holds that step; `text_px(base)` adds it.
- `src/sizing.rs` (input and button text), `src/button/toggle.rs`,
  `src/tab/tab.rs`, `src/input/group.rs`, `src/input/token.rs`,
  `src/menu/menu_item.rs`, `src/menu/popup_menu.rs`, `src/dialog/title.rs`,
  `src/dialog/description.rs` and `src/kbd.rs` use `text_px` in place of
  `text_xs`, `text_sm` and `text_base`.
- `src/lib.rs` exports the `text_scale` module.

To update the library: copy the new version over this one and apply these
changes again.
