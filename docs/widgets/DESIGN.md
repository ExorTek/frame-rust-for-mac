# Desktop widgets: design

Rainmeter-style widgets drawn natively, without a browser or a GPU device. Windows only at first.

## Goals

1. Low resource use: a plain widget costs a few MB and no measurable CPU. Data is only collected
   while a shown widget asks for it, and a widget is only redrawn when what it shows changes.
2. Anyone can make one: a widget is a folder with a `widget.json`. No code is needed.
3. Everything is managed from the app: add, place, resize, configure, lock, remove.

Measured with a throwaway clock prototype (2026-12-27): 3.5 MB private working set and 0.1% of one
core for Direct2D; 82 MB committed and 3% of one core for the same clock with particles through the
scene renderer. Particles and shaders are therefore left out of the default widgets.

## Processes and crates

- `crates/widgets` (`frame-widgets`): format, data sources, drawing, the desktop host.
- `frame-tools widgets`: runs the host, one process for all widgets. `frame-tools render-widget`
  draws a widget to a PNG (for authoring and tests).
- `frame-ui`: the Widgets tab. It owns the list of shown widgets and starts and stops the host.

## Files

- Built-in widgets: `crates/widgets/builtin/<id>/widget.json`, compiled in.
- User widgets: `%APPDATA%\frame-rust\widgets\<id>\widget.json` (plus its images).
- Shown widgets: `%APPDATA%\frame-rust\widgets.json`, written by the app.
- Places on screen: `%APPDATA%\frame-rust\widget-places.json`, written by the host.

## Format

```json
{
  "name": "Clock",
  "description": "Time and date",
  "category": "clock",
  "size": [280, 124],
  "settings": [
    { "key": "accent", "type": "color", "label": "Accent", "default": "#ffffff" }
  ],
  "elements": [
    { "type": "rect", "x": 0, "y": 0, "w": 280, "h": 124, "radius": 18, "fill": "#14161c8c" },
    { "type": "text", "x": 0, "y": 8, "w": 280, "h": 80, "text": "{time:HH:mm}", "size": 58,
      "weight": "light", "color": "{settings.accent}", "align": "center" }
  ]
}
```

Positions and sizes are design units (96 DPI), scaled by the monitor and by the user's size choice.
Any element can be turned with `rotate` (degrees, may be bound) about `pivot` (else its centre),
which is how the hands of an analog clock are drawn.

**Elements:** `rect`, `line`, `circle`, `text`, `matrix` (dot-matrix digits), `image`, `ring`, `bar`,
`graph`, `spectrum`, `calendar`, `button`.

**Bindings:** `{source.field}` or `{source.field:format}` in texts, colours (`{settings.x}`) and
values. There are no expressions; what a widget can reach is exactly the list of sources.

**Sources:** `time`, `cpu`, `memory`, `disk`, `network`, `gpu`, `battery`, `system`, `media`,
`audio`, `weather`, `settings`.

**Actions** (buttons): `media.previous`, `media.toggle`, `media.next`, `calendar.previous`,
`calendar.next`. A widget cannot run programs or open addresses.

## Safety

Widgets are data, not programs: no DLLs, no scripts in this phase. Images are read only from the
widget's own folder, with size limits. The only network access is the weather source, for the city
the user types (Open-Meteo, attribution shown).

## Desktop behaviour

- One layered window per widget, at the bottom of the window order and owned by the desktop, so it
  stays through "show desktop".
- Drag to move; it snaps to screen edges and other widgets. Lock stops dragging.
- Right click: settings, lock, keep on top, remove.
- Places are kept per monitor in design units from the monitor's work area, so they survive scale
  and resolution changes.
- Hidden while a full screen program runs.

## Phases

1. Engine, host, built-in widgets, Widgets tab with settings. (this branch)
2. Edit mode with resize handles, `.framewidget` sharing, user documentation.
3. Visual editor, community gallery.
4. Particle and shader elements, scripts, Rainmeter import if wanted.

## Glass

The layered windows are drawn in software, so the compositor's own blur is out of reach. Instead
`win/scenery.rs` takes a picture of the wallpaper's window (`PrintWindow`, shrunk to 256 pixels) on
a thread of its own, every 2 seconds while it changes and down to every 12 while it does not, and
`backdrop.rs` blurs it when a widget is drawn. A new picture is reached in steps, so that glass over
a moving wallpaper does not jump. Without a wallpaper of ours Windows' own file is read once. The
app's previews take the picture the same way.

## Drawing a set

The first 26 widgets shared one recipe (dark rounded card, one accent, spaced capitals) and were
thrown away: they looked generated. A set starts from a real thing (an enamel clock, a till
receipt, a departure board) or a tradition of lettering, and keeps to its materials, proportions
and type. Two sets must not be mistaken for each other, nor two widgets of a set be one layout
with other data. Widgets drawn on the wallpaper itself set `on_wallpaper` and take the colours
chosen for all.
