- [X] Rework to picking
- [X] Undo/Redo system
- [X] Editor Data
- [X] Keyboard Movement
- [X] UI Layout
- [ ] Tileset Editor
- [ ] Different terrain shapes

Handle vs In-Memory

Handle
+ Async loading
+ Sync manual file changes
+ Works better with Bevy
+ Actually might make it easier to refresh the tilemap?
- Need to rework to handle intermediate state
  - Might need to handle this anyways.
- Requires extra work
  - Never going to be used outside of the editor anyways.
    - Unless it is? Smaller binary size (esp if we have a binary output option). Only downside is cpu work to generate mesh.


In-Memory
+ Easier to work with

Diff vs Direct

Diff
+ More efficient
+ Maps directly to undo/redo
+ More testable
- Can't directly modify tilemap during action: everything needs to have a "preview"

Direct
- Might cause lag
  - Need to regenerate mesh each time anyways
-
