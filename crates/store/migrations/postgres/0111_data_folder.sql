-- The data folder this database goes with: the id written in the folder's `.neo-folder` file. Used on PostgreSQL, where
-- the folder is shared apart from the database and may be missing or be another one; stays empty on SQLite, whose
-- database is in the folder.
CREATE TABLE data_folder (
    id TEXT NOT NULL PRIMARY KEY
);
