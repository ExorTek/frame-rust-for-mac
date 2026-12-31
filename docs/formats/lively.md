# Lively Wallpaper folders

Notes from Lively's public wiki ("Web Guide IV: Interaction", "Web Guide V: System Data") and its
MIT sample wallpapers. No code was taken from Lively.

A wallpaper is a folder (or a `.zip` of one) with `LivelyInfo.json`:

| Key | Meaning |
| --- | --- |
| `Title`, `Desc`, `Author`, `License`, `Tags` | About it; `Tags` may be `null` |
| `FileName` | Entry file; a web address or an absolute path for some, which we refuse |
| `Thumbnail`, `Preview` | Still and moving picture, relative |
| `Type` | A number for the kind; the ending of `FileName` says the same |
| `Arguments` | `--audio`, `--system-nowplaying`, `--pause-event true`, `--system-information`, ... |

`LivelyProperties.json` holds the settings, an object in display order. Each has `type`, `text` and
`value`; the page gets `livelyPropertyListener(name, value)` once for each after loading, then on
every change.

| `type` | More keys | Value for the page |
| --- | --- | --- |
| `slider` | `min`, `max`, `step` (optional) | number |
| `checkbox` | | boolean |
| `textbox` | | text |
| `color` | | `#RRGGBB` |
| `dropdown` | `items` | index from 0 |
| `folderDropdown` | `folder`, `filter` (`*.jpg\|*.png`) | file with its folder, `null` if there is none |
| `label` | | none, only shown |
| `button` | | its `value` when pressed (not supported by us) |

Other calls into the page: `livelyAudioListener(array)` with 128 numbers from low to high,
`livelyCurrentTrack(json)` (`"null"` without a song; `Title`, `Artist`, `AlbumTitle`,
`AlbumArtist`, `Genres`, `Thumbnail` as base64), `livelyWallpaperPlaybackChanged(json)` with
`IsPaused`. Hardware and weather data are not supported by us.
