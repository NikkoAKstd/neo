-- A Group Chat room created from a shared workspace: its members' hidden sessions work in that
-- workspace (shared files), and the room is listed under it. Absent: a plain room.
CREATE TABLE room_workspace (
    room_id   TEXT PRIMARY KEY,
    workspace TEXT NOT NULL
);
CREATE INDEX idx_room_workspace_workspace ON room_workspace(workspace);
