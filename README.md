<p align="center">
    <img alt="RRandR logo"
         src="rrandr/src/res/rrandr.svg"
         width="200"/>
</p>

<h1 align="center">RRandR - A graphical interface to the RandR X Window System extension</h1>

<p align="center">
    <a href="https://github.com/brofi/rrandr/actions/workflows/ci.yml" title="CI status"><img
        alt="CI"
        src="https://img.shields.io/github/actions/workflow/status/brofi/rrandr/ci.yml?branch=master&amp;label=&amp;labelColor=555&amp;logo=github&amp;logoColor=white"/></a>
    <a href="COPYING" title="License"><img
        alt="License: GPL-3.0-or-later"
        src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg?label=&amp;labelColor=555&amp;logo=gnu&amp;logoColor=white"/></a>
    <a href="https://aur.archlinux.org/packages/rrandr-git" title="AUR package"><img
        alt="AUR version"
        src="https://img.shields.io/aur/version/rrandr-git?label=&amp;labelColor=555&amp;logo=archlinux&amp;logoColor=white"/></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="rrandr/src/res/screenshot_dark.png"/>
    <source media="(prefers-color-scheme: light)" srcset="rrandr/src/res/screenshot_light.png"/>
    <img alt="Screenshot of RRandR" src="rrandr/src/res/screenshot_dark.png"/>
  </picture>
</p>

## About

_RRandR_ is a GTK 4 display configuration tool that interfaces with the [X Resize, Rotate and Reflect Extension (RandR)](https://www.x.org/releases/current/doc/randrproto/randrproto.txt).
It covers the everyday capabilities of [xrandr](https://www.x.org/wiki/Projects/XRandR) in an intuitive visual layout.

Built primarily for X11 setups without a desktop environment (as a modern alternative to [ARandR](https://christian.amsuess.com/tools/arandr), [lxrandr](https://github.com/lxde/lxrandr), or [grandr](https://gitlab.freedesktop.org/xorg/app/grandr)), it also works cleanly alongside desktop-integrated display tools.

## Features

**Display configuration**
* Arrange outputs by dragging (with snapping), or position them with coordinates or the keyboard
* Enable, disable, and set a primary output
* Set resolution, refresh rate, rotation, reflection, and scaling
* Automatic revert after a configurable timeout if changes aren't confirmed

**Workflow & integration**
* Human-readable output names and visual output identification
* Live updates when screen configuration changes externally
* Optional [xrandr](https://www.x.org/releases/current/doc/man/man1/xrandr.1.xhtml) command preview with one-click copy
* Run custom hooks on apply and revert
* Keyboard shortcuts and mouse gestures (see `Ctrl + ?`)

**Customization**
* Light and dark theme colors, styling, and popup appearance (see [configuration](#configuration))
* Localization (English, German)

## Installation

For Arch Linux users, a package for _RRandR_ is available in the Arch User Repository ([AUR](https://aur.archlinux.org/)): [rrandr-git](https://aur.archlinux.org/packages/rrandr-git).

### Manual Build & Installation

#### Build

Install build dependencies ([`rustup`](https://rustup.rs/), [`gettext`](https://www.gnu.org/software/gettext/), `gtk4` — names may vary by distribution):

* Arch Linux: `pacman -S rustup gettext gtk4`
* Ubuntu (24.04+): `apt install rustup gettext libgtk-4-dev`

Then clone, build, and run:

```sh
rustup default stable
git clone https://github.com/brofi/rrandr
cd rrandr
cargo build --release
target/release/rrandr
```

#### Install (optional)

Requires `desktop-file-utils`. To install under `/usr/local` instead, build with `LOCALEDIR=/usr/local/share/locale cargo build --release` and adjust the paths below.

```bash
#!/bin/bash
# Run as superuser from project root

# Install binary
install -Dm755 target/release/rrandr -t /usr/bin
# Install license
install -Dm644 COPYING -t /usr/share/licenses/rrandr
# Install logo
install -Dm644 rrandr/src/res/rrandr.svg -t /usr/share/pixmaps
# Install desktop file
desktop-file-install rrandr/src/res/rrandr.desktop
update-desktop-database
# Install translations
mapfile -t linguas < <(sed -En 's/^[[:space:]]*([^#[:space:]]+).*/\1/p' rrandr/po/LINGUAS)
for lang in "${linguas[@]}"; do
    install -Dm644 "target/po/$lang/LC_MESSAGES/rrandr.mo" -t \
        "/usr/share/locale/$lang/LC_MESSAGES"
done
```

## Configuration

_RRandR_ is configured via an optional [TOML](https://toml.io/en/) file.
The first file found in the following order is used:

1. `$XDG_CONFIG_HOME/rrandr/rrandr.toml`
2. `$XDG_CONFIG_HOME/rrandr.toml`
3. `$HOME/.rrandr.toml`

If `$XDG_CONFIG_HOME` is unset, it defaults to `$HOME/.config`.

Custom types:

[//]: # (<mark_config_types>)

* `BorderStyle`: `solid`, `dotted`, `dashed`, `none`
* `Weight`: `thin`, `ultralight`, `light`, `semilight`, `book`, `normal`, `medium`, `semibold`, `bold`, `ultrabold`, `heavy`, `ultraheavy`
* `Color`: Hex RGB string (`#rgb` or `#rrggbb`)

[//]: # (</mark_config_types>)

All available options are listed below, grouped by TOML table.

[//]: # (<mark_config>)

### `[]` Root level configuration

| Attribute | Type | Default | Description |
|-|-|-|-|
| `show_xrandr` | `Boolean` | `false` | Show an optional xrandr command for the current configuration |
| `revert_timeout` | `Integer` | `15` | Time in seconds until applied changes are reverted |
| `apply_hook` | `String` | `` | Execute this child program when the screen configuration has been applied successfully. Useful, for example, to reset a wallpaper when not using a desktop environment. Variable expansion, globs, operators, filename expansion, etc. are not supported. |
| `revert_hook` | `String` | `` | Execute this child program when the screen configuration has been reverted. |

### `[display]` Output area configuration

| Attribute | Type | Default | Description |
|-|-|-|-|
| `snap_strength` | `Float or "auto"` | `auto` | Snapping strength when dragging outputs or `auto`. High values make it more "sticky", while 0 means no snapping. By default, `snap_strength = min_side / 6` where `min_side` is the smallest side of any enabled output in px. E.g. when the smallest screen resolution is Full HD => `snap_strength = 180`. |
| `pos_move_dist` | `Integer` | `10` | Move distance when moving an output via keybindings |
| `output_line_width` | `Float` | `3.5` | Thickness of the output outline in px |
| `output_line_style` | `BorderStyle` | `solid` | Style of the output outline |
| `selection_line_width` | `Float` | `3.5` | Thickness of the selection outline in px |
| `selection_line_style` | `BorderStyle` | `solid` | Style of the selection outline |
| `screen_line_width` | `Float` | `2.5` | Thickness of the screen outline in px |
| `screen_line_style` | `BorderStyle` | `dashed` | Style of the screen outline |

### `[display.font]` Output area font configuration

| Attribute | Type | Default | Description |
|-|-|-|-|
| `family` | `String` | `monospace` | Font family |
| `size` | `Integer` | `12` | Font size in pt |
| `weight` | `Weight` | `bold` | Font weight |

### `[display.colors.light]` Output area light theme colors

| Attribute | Type | Default | Description |
|-|-|-|-|
| `text` | `Color` | `#000000` | Output name text color |
| `output` | `Color` | `#e8e6e3` | Output background color |
| `border` | `Color` | `#d8d4d0` | Output border color |
| `screen` | `Color` | `#cdc7c2` | Screen rectangle color |
| `selection` | `Color` | `#3584e4` | Output selection color |

### `[display.colors.dark]` Output area dark theme colors

| Attribute | Type | Default | Description |
|-|-|-|-|
| `text` | `Color` | `#ffffff` | Output name text color |
| `output` | `Color` | `#202020` | Output background color |
| `border` | `Color` | `#282828` | Output border color |
| `screen` | `Color` | `#1b1b1b` | Screen rectangle color |
| `selection` | `Color` | `#1b68c6` | Output selection color |

### `[popup]` Identify popup configuration

| Attribute | Type | Default | Description |
|-|-|-|-|
| `ratio` | `Float` | `0.125` | Resolution to popup size ratio |
| `padding` | `Float` | `5` | Padding in mm |
| `spacing` | `Float` | `10` | Margin from screen edge in mm |
| `border_width` | `Float` | `1` | Border width in mm |
| `timeout` | `Float` | `2.5` | Time in seconds the identify popup stays on screen |

### `[popup.font]` Identify popup font configuration

| Attribute | Type | Default | Description |
|-|-|-|-|
| `family` | `String` | `Sans` | Font family |
| `size` | `Integer or "auto"` | `auto` | Font size in pt or `auto` |
| `weight` | `Weight` | `bold` | Font weight |

### `[popup.colors.light]` Identify popup light theme colors

| Attribute | Type | Default | Description |
|-|-|-|-|
| `text` | `Color` | `#000000` | Text color |
| `background` | `Color` | `#f6f5f4` | Background color |
| `border` | `Color` | `#cdc7c2` | Border color |

### `[popup.colors.dark]` Identify popup dark theme colors

| Attribute | Type | Default | Description |
|-|-|-|-|
| `text` | `Color` | `#ffffff` | Text color |
| `background` | `Color` | `#353535` | Background color |
| `border` | `Color` | `#1b1b1b` | Border color |

[//]: # (</mark_config>)

## License

This project is licensed under the GNU General Public License v3.0 or later — see [COPYING](COPYING) for details.
