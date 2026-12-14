# Glaze app review

I reviewed the Settings catalogue, shell components and Glaze Files, then tested the Network and Windows pages at half width in nested Glaze. The catalogue originally contained 109 entries across 15 pages. Entries include shortcuts and read-only information, so this count overstates the number of choices a user has to make.

## What makes the apps feel unfinished

The warm paper palette, small corner radius and serif page headings look distinctive together. The most generic parts are repeated cards with little content, explanatory text that repeats a control label, and large empty previews. The worst readability issue was the page crossfade. For a moment two pages of text occupied the same rows.

| Area | Finding | Change or recommendation |
|---|---|---|
| Settings navigation | Long transitions made it hard to tell which page was selected. A card and its heading consumed too much vertical space. | Changed to a short directional slide, tightened heading and row padding, kept the controls at their existing sizes. |
| Appearance | The miniature Settings window left empty space around the sample button. Stroke weight, shadow strength and texture intensity are specialised controls. | Reduced the preview from 156 to 120 pixels. Keep the fine controls in Advanced. Move interface scale up alongside text size if tests show users confuse the two. |
| Animation | Frame logging is a diagnostic. Speed and motion intensity are hard to distinguish by name. | Keep logging under Advanced. Next, demonstrate speed and distance separately in the preview. |
| Windows | The default page hid the shortcuts for common actions, while the workspace editor assumed four desktops. | Surfaced snapping, Task View and swipe help. Read the workspace count when building the page. |
| Network and Bluetooth | Generic errors hid service problems. Rebuilding device rows could leave the list stuck after an action. | Show the Wi-Fi manager, surface service errors and restore focus through the actual widgets. Keep the backend choice automatic. |
| Launcher and taskbar | Exact width, grid columns, tray ordering and date formats are too detailed for first use. Large pinned tiles dominate when an app has a low-resolution icon. | Keep the layout controls under Advanced. Next, limit icon enlargement and test the smallest menu width with long names. |
| Tray | Status icons opened separate pages for routine adjustments. The bell showed little context. | Added a shared Quick Settings design, volume and brightness controls where available, and notification times, bodies and dismissal. |
| Files | A separate card per file would waste space. A row needs a name and just enough metadata to distinguish it. | Used compact folder-first rows, a location field and a filter. Further work includes file transfer, trash and a keyboard shortcut pass. |

## Verification limits

The visual checks covered the light theme at fractional scale. Dark mode, large text, assistive technology and long translations still need a dedicated pass. The standalone iwd UI ran against a private D-Bus fixture. The live network list used NetworkManager.
