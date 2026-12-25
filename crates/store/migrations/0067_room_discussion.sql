-- Per-room discussion length (NULL: the server's `rooms.max_rounds` / `rooms.max_member_messages`).
ALTER TABLE room_settings ADD COLUMN rounds INTEGER;
ALTER TABLE room_settings ADD COLUMN member_messages INTEGER;
