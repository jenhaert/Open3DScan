# Workspace boundaries

**Scanning happens in Scan. Nowhere else.** Never add global Start, Pause, Resume, Stop, recording timer, connection pill, tracking or working-distance controls. A workspace shortcut only navigates; it never arms a device.

| Workspace | Navigation and responsibility | Exclusions |
| --- | --- | --- |
| Scan | One continuous list: capture profile, scanner, mode, exposure, fusion, global marker map and profiles. Only diagnostics has a separate tab. Keep transport fixed above the list. Live preview and physical start belong here. | No generic Apply button for a live hardware update. Never start automatically on a section change. |
| Studio | Edit, Align, Mesh, Texture, Measure. Inspect the active geometry and edit retained data. | No live device HUD, scanner camera attachment, scene-tree resume shortcut or hardware Start. |
| Export | Objects and Projects. Export an eligible target, manage a project or transfer portable archives. | No capture. Selecting a category must not open a file dialog or overwrite data. |
| Calibration | Dedicated wizard with board, poses, solution and result. Require verified scanner identity, ready state and no active laser at entry. | No ordinary scan controls. Do not enable physical Start on return to a non-Scan workspace. |

## Viewport quality

**Qualität / Quality** is a view setting shared by Scan, all Studio categories and Export. Keep it across navigation. Enable it when a displayed point cloud has relative quality values, regardless of which object is active. Split alignment uses the two displayed inputs rather than scene visibility. Light blue indicates low support, orange high support, not accuracy in millimeters. Missing or invalid values use Solid, not a midpoint. Selections retain their highlight and the timeline preview retains its own colors. This view does not change geometry or export colors.

## Transition policy

- Startup opens **Meine Scans / My scans**. Start the native worker with discovery and idle buttons suspended before the first tick. **New scan** enters Scan through the usual queue guard, without arming. Opening a project waits for a new project epoch, then fits the active part in Studio (Export for a document without editable geometry). Failed opens leave the dashboard available. Capture takes priority over the start screen.
- The dashboard lists up to 24 `.raptor-proj` files by modification time, not acquisition time. It combines confirmed document paths in `recent-projects.json` with non-recursive discovery in the working directory, home, Documents/Dokumente, Open3DScan-Scandaten and Open3DScan-Captures. A background reader samples up to 65,536 positions from one cloud or mesh per file, preferring visible clouds over derived meshes. These in-memory thumbnails are not measurements. Missing geometry or unsupported preview data does not prevent normal Open. No raw streams, archive extraction, project writes or device calls are involved in browsing.
- Changing a Studio tab does not rearm the device. Changing workspaces clears transient previews and invalid picks without applying edits.
- While scanning, paused/armed or recording raw data, block navigation away from Scan. A snapshot reporting active capture takes precedence over stale workspace state. Finish recording explicitly before leaving; do not silently stop or abandon it.
- On crossing the Scan boundary, queue `SetIdleButtonsSuspended` before accepting the change. Reject the transition on enqueue failure. This also suppresses the backend’s idle HID polling; do not rely on a hidden button for safety.
- Hardware preferences describe device configuration. They are not a second capture surface. The wizard suspends idle Start while it owns the device. Its progress indicator cannot skip validation steps.
- A valid object is not required for opening a project. Require a suitable active object for object export. Distinguish an empty scene, a missing selection and an unsupported format.
