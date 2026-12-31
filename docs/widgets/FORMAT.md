# Writing a widget

A widget is a folder with a `widget.json` and, if it wants them, pictures and fonts. Yours go in
`%APPDATA%\frame-rust\widgets\<id>\`; saving the file updates the desktop within a second.

```json
{
  "name": "Simple clock",
  "description": "Hours and minutes",
  "category": "clock",
  "set": "Mine",
  "author": "you",
  "size": [200, 90],
  "settings": [
    { "key": "text", "type": "color", "label": "Letters", "default": "#ffffff" }
  ],
  "palettes": [ { "name": "Ink", "values": { "text": "#16181d" } } ],
  "elements": [
    { "type": "text", "w": 200, "h": 90, "text": "{time:HH:mm}", "size": 64, "font": "Jost",
      "color": "{settings.text}", "fit": true }
  ]
}
```

- `category`: `clock`, `calendar`, `system`, `media`, `weather` or `misc`. `set` groups widgets drawn
  alike.
- `"on_wallpaper": true` for one without a background of its own: it takes the `text` and `accent`
  colours the user chooses for all such widgets.
- Sizes are units at 100% scaling. Elements are drawn in order, later ones on top.
- `palettes` are ready-made choices of settings; the user picks one with a click.
- `fonts`: `["MyFont.ttf"]`, files of the folder whose families the texts can name.
- No programs, scripts, web addresses or files outside the folder.

## Every element

| Field | Meaning |
|---|---|
| `type` | which element, see below |
| `x`, `y`, `w`, `h` | its box |
| `visible` | drawn only while this holds: `"{media.playing}"`, `"!{media.present}"`, `"{cpu.usage} > 80"`, `"{settings.style} = tall & {time.hour} >= 18"`. Signs `= != > < >= <=`, joined with `&` (first) and `\|` |
| `opacity` | 0 to 1 |
| `rotate` | degrees clockwise: a number, `"{time.minuteAngle}"`, or a sum such as `"{audio.left} * 0.9 - 45"` |
| `pivot` | `[x, y]` to turn about, in widget units (the box's centre when absent) |
| `shift` | `["{disk.usage} * 1.2", "0"]`: moves the element right and down |
| `repeat` | `{ "count": 7, "dx": 40, "dy": 0, "turn": 0, "from": 0 }`: copies, each moved and turned one step more; `{i}` in any text is the copy's number |

Colours are `"#RRGGBB"`, `"#RRGGBBAA"`, a binding (`"{settings.text}"`), a binding with an alpha
suffix (`"{settings.text}80"`), a gradient `{ "from": "#…", "to": "#…", "angle": 90, "radial": false }`
(0 runs left to right, 90 top to bottom) or `{ "stops": [[0, "#…"], [0.4, "#…"], [1, "#…"]], "angle": 90 }`.
A radial one takes `"center": ["0.3", "0.2"]` (shares of the box; numbers, bindings or sums) and
`"reach": 1.4` (1 ends at the box's edges). Two more paints:

- `{ "glass": 26, "tint": "#ffffff2b", "saturation": 1.3, "letters": "{settings.text}" }`: the
  wallpaper behind the widget, blurred by that many units, with a colour laid over it. `letters`
  names the colour of what is written on it, and keeps the glass dark or bright enough for that. Any
  shape can be glass, and so can text.
- `{ "grain": 0.09 }`: fine specks, 0 to 1, to lie over smooth colours.

## Elements

| `type` | Fields (defaults) |
|---|---|
| `rect` | `fill`, `stroke`, `stroke_width` (1), `radius` (0), `dash`, `shadow` (a soft one, a colour), `shadow_size` (12) |
| `circle` | `fill`, `stroke`, `stroke_width` (1), `dash`: the circle inside the box |
| `line` | `color`, `width` (1), `round`, `dash`: from (x, y) to (x+w, y+h) |
| `path` | `d` (SVG path data from the box's corner), `view` `[w, h]` the data is drawn for (then scaled to the box), `fill`, `stroke`, `stroke_width`, `shadow` (a colour), `shadow_size` (12), `shadow_drop` (0). A second figure inside the first is a hole |
| `symbol` | `name`, `color`, `width` (1.6, of a 24 wide drawing), `filled`. Names: `{weather.icon}`, `sun moon partly cloudy fog rain snow storm drop wind sunrise sunset heart bolt note cpu memory disk down up battery clock play pause next previous thermometer location` |
| `ticks` | marks around a dial: `count`, `length`, `width` (1), `color`, `start` (0 is twelve o'clock), `sweep` (360), `skip` (leaves out every n-th), `value` + `max` (100) + `track` to light only some, as a gauge |
| `text` | `text`, `size` (16), `weight` (thin light regular medium semibold bold black), `font`, `color`, `align` left/center/right, `valign` top/middle/bottom (middle), `spacing`, `uppercase`, `italic`, `fit` (shrinks to the box's width), `wrap`, `line_height` (share of size), `outline` (draws only the edges, this wide), `shadow` (a hard one, a colour), `glow` (light around the letters, a colour), `glow_size` (12), `plain` (without accents, for fonts that lack them). Long text ends in an ellipsis unless `fit` or `wrap` |
| `matrix` | 5x7 dot letters: `text`, `color`, `off`, `align`; or a picture `@sun … @heart`, `@{weather.icon}` |
| `image` | `source` (a file, or `{media.cover}`), `radius` (half the box makes it round), `fit` cover/contain, `duotone` `["#dark", "#light"]` |
| `ring` | `value`, `max` (100), `thickness` (6), `color`, `track`, `start`, `sweep` (360), `dash`, `flat` (ends cut straight) |
| `bar` | `value`, `max` (100), `color`, `track`, `radius`, `vertical` |
| `graph` | `source` (`cpu.usage`, no braces), `max` (the highest seen when absent), `floor` (the least that may be), `color`, `fill`, `width` (2), `style` line/bars, `points` (90) |
| `spectrum` | `style` bars/blocks/wave/radial, `bars` (32), `gap` (3), `color`, `radius`, `mirror`, `segment` (lamp height, or line width of a wave), `off` (unlit lamps, or the fill under a wave), `inner` (radius the rays start at) |
| `calendar` | `color`, `muted` (weekday names, weekends), `accent` (today's mark), `accent_text`, `size` (13), `font`, `weight`, `mark` circle/square/ring/underline, `heads` (true), `others` (colour of the neighbouring months' days), `sunday_first` (`"{settings.sunday}"`) |
| `button` | `action` `media.previous media.toggle media.next calendar.previous calendar.next calendar.today`, `icon` `play pause toggle next previous left right none`, `color`. `none` makes a drawing beneath it clickable |

## Fonts

Installed ones, and these, which come with the app: Barlow Condensed (medium, bold), Big Shoulders
Display (thin to black), Bodoni Moda (regular to black), Caveat (handwriting), Courier Prime, DM Mono
(regular, medium), DSEG7 Classic (digits of an LCD), DSEG14 Classic (letters of one, capitals only: use
`uppercase` and `plain`), Gruppo, Jost (thin to black), Libre Barcode 39 (`*TEXT*`), Limelight, Megrim,
Michroma, Pixelify Sans (regular to bold). A text the font cannot write is set in Segoe UI.

## Values

`{source.field:format}`. Number formats `0`, `00`, `0.0`, `floor`, `bytes`, `rate`, `duration`
(`3:42:00`, `3d 3h`), `uptime` (`3h 42m`), `bar20` (twenty characters of █ and ░). Text formats `upper`, `lower`. A missing
value shows as `–`.

| Source | Fields |
|---|---|
| time | `{time:HH:mm}`; patterns `HH H hh h mm ss tt dddd ddd dd d MMMM MMM MM M yyyy yy`, `'quoted'`; `MMMMM` for a month next to a day number that is a text of its own ("31" and "декабря"). Numbers: `time.h1 h2 m1 m2 s1 s2 d1 d2 o1 o2` (one digit each of hour, minute, second, day and month) `time.hour minute second day month year weekday` (0 is Monday) `hourAngle minuteAngle secondAngle dayProgress weekProgress monthProgress yearProgress moonPhase` (0 new, 0.5 full) `moonLight` (percent) |
| other days | `{time+1d:dddd}` tomorrow, `{time+-1d:d}` yesterday, `{week+0:d}` Monday of this week to `{week+6:d}` Sunday |
| a city's time | a setting `{ "key": "city1", "type": "city", "label": "City", "default": "Tokyo" }` gives `{city1:HH:mm}`, `{city1.hourAngle}`, `{city1.hour}`; its name is `{settings.city1}` |
| calendar | `calendar.month year current`: the month the buttons turned to |
| countdown | `countdown.days hours minutes ready passed`, from a `text` setting `date` (`2027-01-01`; empty means the next New Year) |
| cpu, gpu | `cpu.usage`, `gpu.usage` |
| memory, disk | `usage used free total` (bytes; the system drive) |
| network | `network.down up` (bytes a second) |
| battery | `battery.present level charging` |
| system | `system.uptime` (seconds), `user`, `computer` |
| media | `media.present playing title artist album position duration progress`, `{media.cover}` |
| audio | `audio.left right level`: loudness, 0 to 100, falling like a needle |
| weather | `weather.ready city temperature feels high low humidity wind uv condition icon sunrise sunset sun` (0 at sunrise, 100 at sunset) `daylight`; `weather.celsius highCelsius lowCelsius` whatever unit is shown, for scales and colours; `weather.day0` (today) to `weather.day5`: `.icon .high .low .highCelsius .lowCelsius .condition`. Needs a `text` setting `city`; may have a `choice` setting `units` (`metric`, `imperial`) |
| word | words in the app's language: `processor memory graphics disk free used network download upload battery charging noBattery uptime nothingPlaying playing paused days hours minutes today week month year day until newYear feels humidity wind sunrise sunset moon total waiting clear partly cloudy fog drizzle rain snow storm` |
| settings | `{settings.<key>}` |

Only the sources a shown widget names are read, and it is drawn again only when something it shows
changes. Seconds cost a drawing a second; sound costs thirty. Glass costs a few drawings each time
the wallpaper has moved, looked at every 2 to 12 seconds.

## Settings

```json
{ "key": "text", "type": "color", "label": "Letters", "default": "#ffffff" }
{ "key": "size", "type": "number", "label": "Size", "default": 4, "min": 1, "max": 10, "step": 1 }
{ "key": "seconds", "type": "toggle", "label": "Seconds", "default": true }
{ "key": "style", "type": "choice", "label": "Style", "default": "tall", "options": ["tall", "wide"] }
{ "key": "city", "type": "text", "label": "City", "default": "Istanbul" }
{ "key": "city1", "type": "city", "label": "City", "default": "Tokyo" }
{ "key": "font", "type": "font", "label": "Font", "default": "Jost" }
```

Use the keys `text`, `accent` and `back` for the main colours.

## Trying it

```
frame-tools render-widget <id>... --folder <widgets folder> --out preview.png --scale 2
```

`--idle` shows it with nothing playing, no weather yet and no battery; `--language en`;
`--set accent=#ff0000`; `--on photo.jpg` draws it on a picture, seen through its glass;
`--at 07-14-18-30` (month, day, hour, minute) and `--weather 63,24` (WMO code, °C) show other moments.
`frame-tools render-widget dial-wall@40,60 plain-song@1500,980,1.4 --desktop --on photo.jpg --out desk.png`
puts them on a picture as on a desktop.
