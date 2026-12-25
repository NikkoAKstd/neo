-- A room that follows a Kanban board: the server announces in it the tasks that were completed, blocked or
-- given up (`room_triggers`). `kanban_cursor` is the id of the last event of the board already handled.
ALTER TABLE room_settings ADD COLUMN kanban_board TEXT;
ALTER TABLE room_settings ADD COLUMN kanban_cursor INTEGER NOT NULL DEFAULT 0;
