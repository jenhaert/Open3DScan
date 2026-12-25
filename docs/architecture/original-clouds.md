# Original clouds and project save scope

## Workflow

The **Save** button or **Ctrl+Shift+S** opens the scope dialog. **Ctrl+S** with a known project path and the dedicated Export workspace's project action remain full saves. The estimates cover the `.raptor-proj` file at dialog opening, not external files or a portable archive. They use the project writer with a counting sink, counting each encoded reconstruction separately so the estimate need not retain all of them at once. Large scans can take time and memory to encode. Closing the dialog does not publish a file.

- **Full project** (default): current working nodes, their original clouds or baselines, retained fusion volumes, available measurement timelines, result archives and capture references. External `.raptor-raw` camera recordings are not embedded. Use a portable archive to transfer external dependencies.
- **Current state only**: a separate new file containing the current scene, including hidden working nodes, meshes, features and measurements. No retained original buffers, TSDF, timeline, reconstruction iteration archives, capture references or capture report. This does not change the open document, its source buffers or its quick-save path. Publication uses a same-directory hard link and fails rather than overwriting an existing file or falling back to replacement on an unsupported filesystem. An empty scene only permits full save.

In the left scene tree **Original** means the first finalized cloud, not camera frames or a log of edits. An existing project without this data, a compact copy or a derived cloud instead provides a **Baseline**: only the data actually available at load or creation. No deleted points from before that baseline can be recovered by cloning. The source child cannot be selected as an edit target. **Clone** hides the working parent and activates an independent editable node from the stored source, including its initial pose and point attributes. A clone has no acquisition cursor. Undo/redo covers cloning within the session; neither save mode serializes the session undo stack.

## Storage and compatibility

The opaque reconstruction field can contain `SCNBASE1`: SHA-256 of the remaining body, owner node ID, byte length of the existing working reconstruction and that payload, followed by provenance and channel flags, transform, spacing, points, markers and original source bindings. Integers and floats are little-endian. Bindings carry their own pose, support, owners and noise policy. A shared volume references the corresponding working source by index and origin; a detached source (for example after timeline seek) carries its own snapshot. No nested projects or external paths are decoded from this envelope. Validation happens before replacing the active scene.

Unchanged implicit baselines need no envelope. New readers accept legacy projects. **Older readers that do not know `SCNBASE1` cannot open full projects containing it.** Keep a copy of the old file when using both versions. Clones share original buffers in memory via copy-on-write, but each saved working node is self-contained; multiple variants can increase the full project size.

Device-free tests: `cargo test -p scan-backend original_cloud`, `cargo test -p scan-app original_cloud`. For a private, pre-envelope project, point `SCAN_ORIGINAL_PROJECT` at a read-only test copy and run `cargo test --release -p scan-backend --test original_cloud original_cloud_real_project -- --ignored --nocapture`. Only temporary output files are written.
