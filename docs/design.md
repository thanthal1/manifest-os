# Manifest OS — design guide

How Manifest OS looks and reads: the installer, the live ISO, the welcome
shell, and anything else Manifest OS itself puts on screen.

## The principle: Manifest OS is the frame, not the picture

Manifest OS builds whatever system a manifest describes. The manifests, and the
templates people share, are where visual taste lives. Each one has its own
visual philosophy, and that's the point.

So Manifest OS's own look is deliberately plain. A strong house style would
quietly make every system built with it look like ours. That breaks the same
idea as the build philosophy: Manifest OS decides only what a manifest can't.

- **Templates may be as bold as they like.** AQUA is one example: a manifest
  with its own greeter, wallpapers and visual identity. It's a template, never
  the house style.
- **Manifest OS's own screens stay neutral** around them: a catalog page shows
  each template's own description and screenshot inside plain chrome.
- **An installed system gets no Manifest OS styling** beyond its identity (its
  name and logo in `os-release`). That identity is declared by the Manifest OS
  base manifest, like everything else about the installed system, and any
  manifest can override it. The base manifest is
  [`assets/base.json`](../assets/base.json).

## Use the platform's defaults

The graphical installer is GTK 4 with libadwaita, used as it ships.

- **Stock widgets and style classes only**: `boxed-list`, `card`, `heading`,
  `dim-label`, `suggested-action`, `destructive-action`, `pill`. Custom CSS is
  for layout (spacing, sizes), never for colour or decoration.
- **No palette of our own.** Colours come from libadwaita's semantic roles: the
  system accent, plus destructive, warning and success. On the live ISO that's
  libadwaita's default accent.
- **Light and dark follow the system preference.** Never force one.
- **The platform's UI font**, at the platform's sizes. Monospace only for
  manifest text, paths and commands.
- **Icons from the system icon theme**, symbolic where GTK expects symbolic.

If a screen needs something the defaults can't do, that's a reason to rethink
the screen, not to add styling.

## The logo

The logo is the manifest's braces: `{ }`.

- **Monochrome.** It's drawn in the current foreground colour
  (`stroke="currentColor"` in [`assets/manifest-os-logo.svg`](../assets/manifest-os-logo.svg)),
  so it fits any theme, light or dark. It never carries a brand colour.
- **Wordmark:** "Manifest OS" set in the UI font, regular weight, beside or
  under the braces. No custom lettering.
- **In a terminal:** the plain characters `{ }`, or the ASCII art from `arch-reference`'s
  `src/logo.txt`, uncoloured.

## Layout of the installer

- **A wizard: one decision per page.** Each page has a title, one sentence
  saying what the page is for, its content, and a bar with Back and Continue
  that's always visible.
- **Pages:** welcome and network → choose a manifest → its questions → disk →
  account → review → install → done.
- **The questions page is drawn from the manifest's `survey`.** Each question
  type the engine defines maps to one stock widget:

  | Survey type | Widget |
  |---|---|
  | `text`, `path` | `AdwEntryRow` (`path` adds a file chooser button) |
  | `secret` | `AdwPasswordEntryRow` |
  | `boolean` | `AdwSwitchRow` |
  | `select` | `AdwComboRow` |
  | `multiselect` | one `AdwSwitchRow` per option, in a group |
  | `number` | `AdwSpinRow`, bounded by `min` and `max` |
  | `color` | a row with a `GtkColorDialogButton` |

  Each question's `description` is the row's subtitle (under the row, for
  entries, which have none). Each `section` is a group with its heading, and
  a question whose `when` doesn't hold is hidden. Nothing on the page is
  hardcoded per desktop or driver, and answers are checked by the engine's own
  rules (required, pattern, options, min and max), not the installer's.
- **Review shows the manifest that will be applied**, as text, plus a plain
  statement of what happens to the disk. The manifest is the source of truth,
  so the user sees the real thing, not a summary of it.
- **Destructive steps are named plainly** and use `destructive-action`: "Erase
  /dev/sda and install", never "Continue".

## Writing

- **Plain and short.** Say what will happen, in the user's terms: "This erases
  everything on Samsung SSD 980 (500 GB)."
- **Name the thing, not the mechanism:** "Choose a setup", not "Select a
  manifest source".
- **Errors say what went wrong and what to do next**, in one or two sentences:
  "No internet connection. Connect to Wi-Fi or plug in a cable, then try
  again."
- **No exclamation marks, no jokes**, and no marketing on screens people use to
  get something done.
