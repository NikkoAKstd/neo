-- Options of a cron job that upstream's `cronjob_manage` has and the base table does not:
-- `repeat` (run this many times, then complete), `workdir` (a declared host root folder the run
-- works in, `@name[/sub]`), `skills` (names of skills the run is told to load) and `context_from`
-- (ids of jobs whose last output the run receives as data). A side table: the job row and every
-- query on it stay as they were; no row means no option. Removed with the job.
CREATE TABLE cron_job_options (
    job_id       TEXT PRIMARY KEY REFERENCES cron_jobs(id) ON DELETE CASCADE,
    repeat_times INTEGER,
    repeat_done  INTEGER NOT NULL DEFAULT 0,
    workdir      TEXT,
    skills       TEXT NOT NULL DEFAULT '[]',
    context_from TEXT NOT NULL DEFAULT '[]'
);
