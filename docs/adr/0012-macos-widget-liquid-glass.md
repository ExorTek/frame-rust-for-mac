# 0012: Liquid Glass for desktop widgets on macOS

Status: accepted, 2026-12-29. Result of the v3.8.0 Phase W2 spike (`PLAN.md`).

## Context
Upstream's widgets have a `glass` paint: the wallpaper behind the widget, blurred
(`crates/widgets/src/backdrop.rs`). On Windows the host takes small pictures of the wallpaper
windows. The owner decided (2026-12-28) that on macOS 26 and later this paint is the system's
Liquid Glass (`NSGlassEffectView`), and before 26, and in the app's previews, a blurred still of
the running wallpaper. The widgets are drawn in software with Core Graphics into one `CALayer` per
widget window, at desktop icon level + 1.

## Findings
Spike on macOS 27.3.1 with a live (video) wallpaper running, the owner looking at the screen:
1. `NSGlassEffectView` (found with `NSClassFromString`) shows real Liquid Glass at desktop icon
   level + 1, over the live wallpaper window: the light and bending at the edge that Control Center
   has.
2. The shape is the view's `cornerRadius`: a box with round corners, a capsule, or a circle (half
   the side). A star made with a `CAShapeLayer` mask on the view gave no glass look. The private
   path properties (`_path`, `_variant`, ...) are left alone.
3. The `regular` style looks like Control Center; `clear` was judged worse.
4. The system draws its own rim light and shadow. The first try kept the Frost designs' own shadow,
   white top sheen and thin rim over the glass; the owner did not like the doubled edges. With
   those left out, the owner accepted the look.
5. The view's public API: `contentView`, `style`, `tintColor`, `cornerRadius`,
   `cornerConfiguration`; `NSGlassEffectContainerView` (`spacing`) joins nearby glass.

## Decision
- The renderer plans each draw (`render::plan_glass`): glass in a box or circle that is not turned,
  with nothing drawn into the picture under it, is left out of the picture and reported as a
  `GlassRegion`. A box at the same left, top and width that holds only a shadow, light paint or a
  light rim is that glass's decoration and is left out too. Glass that is turned, glass letters,
  paths, and glass under something drawn before it stay in the picture, blurred.
- The host (`macos/glass.rs`) keeps one `NSGlassEffectView` per region under the picture's view,
  `regular` style, with the corner, the paint's tint (its own opacity) and the element's opacity.
  The class is looked up at run time; without it (macOS 14.2 to 25) everything is blurred.
  `FRAME_WIDGETS_GLASS_BLUR=1` forces the blurred look for testing.
- The blurred still: the app writes a still of each display's running wallpaper to
  `widget-scenery/<display id>.<ext>` with the stills it makes for the desktop picture
  (`static_wallpaper.rs`), while any widget is on, whether the desktop picture setting is on or not.
  Web and Live2D wallpapers give their project's preview picture. A display without one shows
  macOS's desktop picture. The widget host (`macos/scenery.rs`) reads them again when they change;
  the Widgets tab uses the same for its desktop and for glass in its pictures.

## Alternatives
- Capture the wallpaper window (ScreenCaptureKit, `CGWindowListCreateImage`): follows moving
  wallpapers, but needs the Screen Recording permission. Declined by the owner.
- A worker writes its own frames now and then: follows motion without a permission, but every
  worker type needs new code. Not now.
- A mask for any shape on the glass view: gives no Liquid Glass (finding 2).
- The widget's text inside the glass view's `contentView`: the text is part of one software
  picture, so it would not take the glass's adaptive colours either.

## Consequences
- A moving wallpaper shows the still it started with behind blurred glass; native glass shows the
  live wallpaper.
- A scene still is rendered off screen (`frame-tools render-scene`) on each wallpaper change while
  widgets are on, as with the desktop picture setting.
- Designs keep working on Windows and in previews unchanged; only the macOS host leaves the
  decoration out, and only around glass the system draws.
