CREATE TABLE IF NOT EXISTS catalog (
    id TEXT PRIMARY KEY,
    subject TEXT NOT NULL,
    activity TEXT NOT NULL,
    number TEXT NOT NULL,
    directory TEXT NOT NULL,
    UNIQUE(subject, activity, number)
) STRICT;
PRAGMA user_version = 1;
