CREATE TABLE trial (
    id TEXT PRIMARY KEY,
    snapshot TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    offset_s INTEGER,
    ended_ms INTEGER,
    end_offset_s INTEGER,
    duration_ns INTEGER,
    active_ns INTEGER,
    committed INTEGER NOT NULL DEFAULT 0,
    left_count INTEGER NOT NULL DEFAULT 0,
    right_count INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'incomplete',
    reason TEXT,
    CHECK (state IN ('incomplete', 'completed'))
) STRICT;

CREATE TABLE observation (
    trial_id TEXT NOT NULL REFERENCES trial(id),
    record_no INTEGER PRIMARY KEY,
    accept_no INTEGER NOT NULL UNIQUE,
    segment INTEGER NOT NULL CHECK (segment > 0),
    side TEXT NOT NULL CHECK (side IN ('L', 'R')),
    side_no INTEGER NOT NULL CHECK (side_no > 0),
    rx_ns INTEGER NOT NULL CHECK (rx_ns >= 0),
    host_unix_ms INTEGER NOT NULL,
    frame_in_chunk INTEGER NOT NULL,
    device_tick INTEGER,
    device_seq INTEGER,
    p1_v REAL NOT NULL, p2_v REAL NOT NULL, p3_v REAL NOT NULL,
    p4_v REAL NOT NULL, p5_v REAL NOT NULL, p6_v REAL NOT NULL,
    ax_g REAL NOT NULL, ay_g REAL NOT NULL, az_g REAL NOT NULL,
    gx_dps REAL NOT NULL, gy_dps REAL NOT NULL, gz_dps REAL NOT NULL,
    battery_v REAL NOT NULL,
    raw BLOB NOT NULL,
    UNIQUE (side, side_no)
) STRICT;
CREATE INDEX by_time ON observation(rx_ns, record_no);
CREATE INDEX by_side ON observation(side, rx_ns, record_no);

CREATE TABLE trial_event (
    id TEXT PRIMARY KEY,
    trial_id TEXT NOT NULL REFERENCES trial(id),
    kind TEXT NOT NULL CHECK (kind IN ('start','mark','pause','resume','lost','restored','delay','end')),
    accept_no INTEGER NOT NULL UNIQUE,
    after_record INTEGER NOT NULL CHECK (after_record >= 0),
    at_ns INTEGER NOT NULL CHECK (at_ns >= 0),
    host_unix_ms INTEGER NOT NULL,
    segment INTEGER NOT NULL CHECK (segment > 0),
    dropped_left INTEGER NOT NULL DEFAULT 0,
    dropped_right INTEGER NOT NULL DEFAULT 0,
    link_change TEXT
) STRICT;
CREATE INDEX events_by_time ON trial_event(at_ns, accept_no);

CREATE TABLE marker_note (
    id TEXT PRIMARY KEY,
    marker TEXT NOT NULL REFERENCES trial_event(id),
    edited_ms INTEGER NOT NULL,
    note TEXT NOT NULL
) STRICT;
CREATE INDEX notes_by_marker ON marker_note(marker);
PRAGMA user_version = 4;
