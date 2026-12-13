# Reqster changes to gpui-component 0.13.0

An untouched copy of gpui-component 0.13.0 (Apache 2.0 license, see
LICENSE-APACHE), except for these two changes so the mouse cursor is the
hand on everything that can be pressed:

- `src/button/button.rs`: every enabled button shows the hand (before, only
  link and text buttons did). This covers the X that closes dialogs, the X
  on notifications and the X that clears a field.
- `src/menu/menu_item.rs`: enabled menu items show the hand.

To update the library: copy the new version over this one and apply these
two changes again.
