-- A room that is an open channel: no cap on the turns of a discussion (it still ends when nobody is cited
-- any more, or at Stop), optionally bounded in time (`duration_s`, NULL: no time limit).
ALTER TABLE room_settings ADD COLUMN open INTEGER NOT NULL DEFAULT 0;
ALTER TABLE room_settings ADD COLUMN duration_s INTEGER;
