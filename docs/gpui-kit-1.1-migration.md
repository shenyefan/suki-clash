# GPUI Kit 1.1 migration review

## Scope

The project already uses GPUI Kit components for the main retained controls. The
1.1.0 release adds multiple selection for `Table`, `List`, and `Tree`, TabBar
reordering, labelled-component accessibility IDs, and fixes for input, dialog,
text selection, and RTL behavior.

## Current usage and replacement decisions

| Area | Current implementation | 1.1 capability | Decision |
| --- | --- | --- | --- |
| Logs | `component::table::DataTable` with `TableDelegate` | Table virtualization and multiple selection | Keep the native table. Add multi-select only if log batch actions need it. Do not replace the delegate with a second table implementation. |
| Profiles and overrides | GPUI Kit `VirtualList`, native `TabBar`, `Checkbox`, `Switch`, menus and dialogs | Virtualized list, TabBar behavior, labelled accessibility IDs | Keep the current components. Audit labels and add stable accessibility IDs where the component exposes the new builder. |
| Proxy groups and nodes | Application-owned grouping, filtering and grid layout over a GPUI scroll handle | No equivalent domain-aware proxy grid | Keep the domain layout. Replacing it with `List` would lose group headers, expansion, health state and grid columns. |
| Settings and forms | GPUI Kit `Input`, `Select`, `Checkbox`, `Switch`, form helpers and dialogs | Input IME/blur fixes and dialog focus fixes | Keep native controls. Remove only wrappers that duplicate behavior after compiling against 1.1. |
| Tray popup | GPUI window and application-owned command projection | No tray or platform status-item component | Keep the platform boundary. GPUI Kit cannot own Windows shell registration. |
| Drag reorder | Native GPUI drag/drop with application-specific profile rules | TabBar `on_reorder` | Use `on_reorder` only for actual tabs. Profile and override ordering has domain validation and must remain application-owned. |

## Performance opportunities

- Keep `VirtualList` and `DataTable` as the single scroll owners. Do not add a
  second list or rebuild retained entities during `render`.
- Use the 1.1 accessibility text-run reuse and table header virtualization by
  upgrading the dependency. No application-side cache is needed for these.
- Keep proxy node filtering and sorting outside `render`. The current page
  derives filtered groups before layout, which is the correct ownership point.
- Review remaining custom clickable `div` elements and replace only those that
  duplicate a Button, Checkbox, Switch, Tab, or menu interaction.

## Verification required

After the stable Rust toolchain is available, run formatting, Clippy, the unit
tests, and the four platform builds. Then perform a real-window check for logs,
profiles, proxy groups, dialogs, focus, and the tray recovery path.
