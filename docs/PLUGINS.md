# Plugins

*Leia em [português](PLUGINS.pt-BR.md).*

A plugin extends Panorama through the extension points the app offers. Most plugins
are declarative: a `plugin.json` plus the files it points to, no code.

For a complete plugin that uses every extension point (two themes, two fonts, a new
language and an extension mapping), see
[panorama-gatinhos](https://github.com/FlavioDias97/panorama-gatinhos).

## Where plugins live

Each plugin is a folder in the `plugins` folder of the Panorama config directory:

| Platform | Folder |
| --- | --- |
| Linux | `~/.config/panorama/plugins/` |
| macOS | `~/Library/Application Support/panorama/plugins/` |
| Windows | `%APPDATA%\panorama\plugins\` |

Dev builds use `panorama-dev` instead of `panorama`. **Settings → Plugins** lists the
installed plugins, shows the folder and opens it. Changes in the folder show up right
away, no restart needed. Plugins are on when installed and can be switched off there.

## The manifest

```json
{
  "id": "nord",
  "name": "Nord",
  "version": "1.0.0",
  "description": "Arctic, north-bluish colors.",
  "author": "Someone"
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `id` | yes | lowercase letters, digits and dashes; must match the folder name |
| `name` | yes | shown in Settings |
| `version` | yes | `major.minor.patch`, optionally with a pre-release or build suffix |
| `description` | no | shown under the name |
| `author` | no | shown when there is no description |

A plugin whose manifest is missing or invalid is listed in Settings with the reason.

`contributes` (optional) lists what the plugin adds. Each kind is described below.

## Themes

```json
{
  "contributes": {
    "themes": [
      {
        "id": "dark",
        "label": "Nord Dark",
        "kind": "dark",
        "colors": { "surface-1": "#2e3440", "text-1": "#d8dee9", "accent": "#88c0d0" },
        "terminal": {
          "foreground": "#d8dee9",
          "cursor": "#d8dee9",
          "ansi": ["#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
                   "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4"]
        }
      }
    ]
  }
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `id` | yes | lowercase letters, digits and dashes; unique within the plugin |
| `label` | yes | shown in Settings; by convention ends in "Dark" or "Light" |
| `kind` | yes | `dark` or `light` |
| `colors` | no | values for the app's CSS variables, without the leading `--` |
| `terminal.foreground` / `terminal.cursor` | no | default text and cursor color |
| `terminal.ansi` | no | the 16 ANSI colors (normal 0-7, then bright 8-15), used for text and backgrounds |
| `background.image` | no | an image inside the plugin drawn behind the canvas (`.svg`, `.png`, `.gif`, `.webp`, `.avif`, `.jpg`); it may be animated |
| `background.opacity` | no | `0` to `1`, default `1` |

A theme is drawn on top of the built-in theme of its kind, so it only needs the values
it changes. **Settings → Appearance** shows a picker for the dark and the light theme
once a plugin adds one; *System* switches between the two. If the plugin is switched
off or removed, Panorama goes back to its own theme.

Colors a theme can set: `surface-1..3`, `surface-popup`, `border-1..3`, the line colors below, `text-1`, `text-strong`,
`text-muted`, `text-dim`, `accent`, `danger`, `run-glyph`, `run-fill`, `run-on-fill`,
`stop-fill`, `stop-on-fill`, `fill-hover`, `fill-press`, `hover-1..3`, `hover-soft`,
`pill-bg`, `minimap-bg`, `note-surface`, `note-ink`, `shadow-island`, `shadow-tile`, `shadow-pop`, `shadow-modal`,
and the code colors `shiki-foreground`, `shiki-token-comment`, `shiki-token-punctuation`,
`shiki-token-link`, `shiki-token-keyword`, `shiki-token-string`,
`shiki-token-string-expression`, `shiki-token-constant`, `shiki-token-parameter`,
`shiki-token-function`. The tables below list the rest.

A name Panorama does not know is skipped and **Settings → Plugins** says so; the rest of the
theme still applies. Versions before this rule reject the whole plugin instead.

### Meaning colors

One value colors the same idea everywhere. The names marked with "follows" take that value
until the theme sets them.

| Name | Colors | Default |
| --- | --- | --- |
| `warning` / `success` | things that need attention / that went well | |
| `on-accent` / `on-danger` | text on buttons filled with `accent` / `danger`; set it to a dark color with a light accent | white |
| `selected-fill` / `segment-active` | the selected row or tab / the active segment of a switch | `selected-fill` follows `accent` |
| `scrollbar-ink` | scrollbars | follows `text-1` |
| `scrim` | the shade behind dialogs | |
| `status-busy` / `status-idle` / `status-alert` | agent state in the sidebar, tiles and minimap | `status-idle` follows `run-glyph`, `status-alert` follows `warning` |
| `diff-add` / `diff-del` / `diff-modify` | changed lines and line counts | the first two follow `success` and `danger` |
| `git-added`, `git-modified`, `git-deleted`, `git-renamed`, `git-untracked`, `git-conflicted` | file names in the Git views | |
| `chat-warning` / `chat-success` | notices in chat tiles | follow `warning` / `success` |
| `chat-ask` / `chat-ask-strong` / `chat-ask-ink` | questions waiting for an answer: fill, text and text on the fill | |
| `chat-code` | inline code in chat tiles | |
| `chat-diff-add-bg`, `chat-diff-del-bg`, `chat-diff-add-sign`, `chat-diff-del-sign` | diffs in chat tiles | follow `diff-add` / `diff-del` |
| `term-selection` / `term-search` / `term-search-active` | terminal selection, search matches and the current match; keep them translucent | |
| `canvas-dot` / `minimap-tile` | the canvas dots and the minimap view outline / tiles in the minimap | |

### Corners

`radius-xs` (default `3px`), `radius-sm` (`4px`), `radius-md` (`6px`), `radius-lg` (`8px`)
and `radius-xl` (`10px`) set how round corners are, from small marks to dialogs. Each goes
from `0px` to `24px`. Dots, pills and switches stay round.

```json
"colors": { "radius-xs": "0px", "radius-sm": "0px", "radius-md": "0px", "radius-lg": "0px", "radius-xl": "0px" }
```

### Borders

The built-in themes only draw faint hairlines around panels and menus. A theme that sets any of `border-1..3`
gets full outlines everywhere, with nothing else to do:

```json
"colors": { "border-1": "#262e3d", "border-2": "#2f384a", "border-3": "#3c485f" }
```

To choose where lines show, set them by role. These win over the values above, and
`transparent` hides a line:

| Name | Draws | With `border-1..3` set |
| --- | --- | --- |
| `line-island` | the outline of the canvas, panels and tiles | `border-1` |
| `line-island-active` | the outline of the focused panel | `border-3` |
| `line-divider` | lines under headers and between rows | `border-1` |
| `line-control` | the outline of buttons and chips | `border-2` |
| `line-control-active` | that outline on hover | `border-3` |
| `line-field` | the outline of text fields and tab switches | `border-2` |
| `line-field-active` | that outline while typing | `border-3` |
| `line-popup` | the outline of menus, dialogs and tooltips | `border-2` |
| `control-fill` | the fill of buttons that rely on it to be seen | `transparent` |
| `field-fill` | the fill of text fields and tab switches | `surface-1`, as without them |

For example, stronger panel outlines only: `"colors": { "line-island": "#2f384a" }`.

Three more values set how much of the canvas shows through the tiles: `tile-alpha`
(tile body, `30%` to `100%`, default `62%`), `tile-chrome-alpha` (tile header, `30%` to
`100%`, default `90%`) and `tile-blur` (blur behind tiles, `0px` to `32px`, default `16px`).

The background fills the canvas behind the tiles and stays put while you pan. It is
hidden while a tile is fullscreen and when the system asks to reduce motion. An
animated background costs processing every frame while it shows (an animated SVG can
keep a CPU core busy), so prefer a still image unless the animation is the point; the
cost goes away as soon as another theme is chosen.

## Fonts

```json
{
  "contributes": {
    "fonts": [
      {
        "family": "Iosevka Term",
        "monospace": true,
        "files": ["fonts/regular.woff2", { "path": "fonts/bold.woff2", "weight": 700 }]
      }
    ]
  }
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `family` | yes | letters, digits, spaces, dots, dashes or underscores; unique within the plugin |
| `monospace` | no | `true` lets the font be used for code and the terminal; default `false` |
| `files` | yes | font files inside the plugin folder (`.woff2`, `.woff`, `.ttf`, `.otf`) |
| `files[].weight` | no | `100` to `900`, default `400` |
| `files[].style` | no | `normal` or `italic`, default `normal` |

A file can be given as a plain path when it is the regular face. **Settings →
Appearance** shows a picker for the interface font, the code font (editor and diff)
and the terminal font once a plugin adds one. Only the chosen fonts are read, when
they are chosen. The terminal measures the chosen font, so columns keep matching the
tile width. If a font cannot be read, or its plugin is switched off, Panorama goes
back to its own font. Font files are read once per session; replacing them takes
effect after a restart.

## Languages

```json
{
  "contributes": {
    "languages": [
      { "id": "mylang", "extensions": [".my"], "grammar": "syntaxes/mylang.tmLanguage.json" },
      { "id": "groovy", "extensions": [".jenkins"] }
    ]
  }
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `id` | yes | lowercase letters, digits and `+ # . -`; unique within the plugin |
| `extensions` | no | file extensions like `.my` that use this language |
| `grammar` | no | a TextMate grammar (`.json`, with a `scopeName`) inside the plugin |

A language needs a `grammar`, `extensions`, or both:

- **With a grammar**, the plugin brings a language Panorama does not know. Files with its
  extensions, and fenced code blocks tagged with its `id`, are colored with it.
- **Without a grammar**, the extensions are mapped to a language Panorama already knows
  (`id` is that language, e.g. `groovy`).

Coloring follows the active theme's code colors, in the editor, the diff viewer and
Markdown code blocks. A grammar is read the first time a file needs it; changes to a
grammar apply to files opened afterwards.

## Limits

- Plugins only change what the extension points expose. They cannot restyle or replace
  parts of the app.
- Plugins apply to the desktop app only, not to the phone app.
- The terminal font keeps Panorama's size and line height and draws cell by cell, so
  it must be monospaced and ligatures are not shown.
- Languages bring coloring only: no completion, linting or other editor features.
- In the terminal, ANSI white (7) and bright white (15) arrive as the same color, so a
  theme cannot tell them apart; bright white wins.
