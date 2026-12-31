CREATE TABLE workspace (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    revision INTEGER NOT NULL,
    last_page TEXT
);
INSERT INTO workspace VALUES (1, 0, NULL);

CREATE TABLE tab_session (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    data TEXT NOT NULL
);

CREATE TABLE pages (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    trashed INTEGER NOT NULL CHECK (trashed IN (0, 1)),
    wide INTEGER NOT NULL DEFAULT 0 CHECK (wide IN (0, 1)),
    icon TEXT,
    position INTEGER NOT NULL,
    mind_map TEXT
);
CREATE TABLE page_covers (
    page TEXT PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE,
    data BLOB NOT NULL
);
CREATE TABLE page_parents (
    child TEXT PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE,
    parent TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    CHECK (child <> parent)
);
CREATE TABLE page_locks (
    page TEXT PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE
);

CREATE TABLE blocks (
    id TEXT PRIMARY KEY,
    page TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    depth INTEGER NOT NULL,
    kind TEXT NOT NULL,
    rich_text TEXT NOT NULL,
    plain_text TEXT NOT NULL
);
CREATE INDEX blocks_order ON blocks(page, position);
CREATE TABLE block_attachments (
    block TEXT PRIMARY KEY REFERENCES blocks(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    data BLOB NOT NULL
);

CREATE TABLE collections (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    icon TEXT,
    parent TEXT REFERENCES pages(id),
    position INTEGER NOT NULL
);
CREATE TABLE properties (
    id TEXT PRIMARY KEY,
    collection TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    data TEXT NOT NULL
);
CREATE TABLE views (
    id TEXT PRIMARY KEY,
    collection TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    data TEXT NOT NULL
);
CREATE TABLE records (
    page TEXT PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE,
    collection TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    property_values TEXT NOT NULL
);
CREATE INDEX records_collection ON records(collection);
CREATE TABLE record_tracking (
    collection TEXT PRIMARY KEY REFERENCES collections(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
CREATE TABLE record_tracking_items (
    collection TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    parent INTEGER NOT NULL CHECK (parent IN (0, 1)),
    page BLOB NOT NULL CHECK (length(page) = 16),
    data BLOB NOT NULL,
    PRIMARY KEY (collection, parent, page)
) WITHOUT ROWID;

CREATE TABLE chat_threads (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    updated_ms INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    header TEXT NOT NULL,
    message_count INTEGER NOT NULL CHECK (message_count > 0)
);
CREATE INDEX chat_activity ON chat_threads(updated_ms);
CREATE TABLE chat_messages (
    thread TEXT NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    body TEXT NOT NULL,
    images TEXT,
    PRIMARY KEY (thread, position)
) WITHOUT ROWID;

CREATE TABLE library (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    favorites TEXT NOT NULL,
    trashed_databases TEXT NOT NULL
);
INSERT INTO library VALUES (1, '[]', '[]');

CREATE TABLE workspace_metadata (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    name TEXT NOT NULL,
    workspace_id TEXT,
    merged_sources TEXT NOT NULL
);
CREATE TABLE saved_searches (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    query TEXT NOT NULL
);
CREATE TABLE ai_system_prompt (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    page TEXT NOT NULL
);
CREATE TABLE organizer (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    journal TEXT NOT NULL,
    inbox TEXT
);
CREATE TABLE automations (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    data TEXT NOT NULL
);

CREATE TABLE templates (
    id TEXT PRIMARY KEY,
    snapshot TEXT NOT NULL
);
CREATE TABLE template_media (
    template TEXT NOT NULL REFERENCES templates(id) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (template, owner)
);
CREATE TABLE widget_media (
    block TEXT NOT NULL REFERENCES blocks(id) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (block, owner)
);
CREATE TABLE property_files (
    page TEXT NOT NULL REFERENCES records(page) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (page, owner)
);

CREATE TABLE page_edits (
    page TEXT PRIMARY KEY REFERENCES pages(id) ON DELETE CASCADE,
    edited INTEGER NOT NULL
);
CREATE TABLE page_versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    page TEXT NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    created INTEGER NOT NULL,
    name TEXT,
    title TEXT NOT NULL,
    snapshot BLOB NOT NULL
);
CREATE INDEX versions_by_page ON page_versions(page, id DESC);
CREATE TABLE version_blobs (
    digest BLOB PRIMARY KEY,
    data BLOB NOT NULL
) WITHOUT ROWID;
CREATE TABLE version_files (
    version INTEGER NOT NULL REFERENCES page_versions(id) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    digest BLOB NOT NULL REFERENCES version_blobs(digest),
    PRIMARY KEY (version, owner)
);
CREATE INDEX files_by_digest ON version_files(digest);
CREATE TRIGGER release_version_file AFTER DELETE ON version_files BEGIN
    DELETE FROM version_blobs WHERE digest = OLD.digest AND NOT EXISTS
        (SELECT 1 FROM version_files WHERE digest = OLD.digest);
END;

CREATE VIRTUAL TABLE title_search USING fts5(title, content=pages, content_rowid=rowid);
CREATE VIRTUAL TABLE block_search USING fts5(plain_text, content=blocks, content_rowid=rowid);

CREATE TRIGGER title_insert AFTER INSERT ON pages BEGIN
    INSERT INTO title_search(rowid, title) VALUES (new.rowid, new.title);
END;
CREATE TRIGGER title_delete AFTER DELETE ON pages BEGIN
    INSERT INTO title_search(title_search, rowid, title) VALUES ('delete', old.rowid, old.title);
END;
CREATE TRIGGER title_update AFTER UPDATE OF title ON pages WHEN old.title <> new.title BEGIN
    INSERT INTO title_search(title_search, rowid, title) VALUES ('delete', old.rowid, old.title);
    INSERT INTO title_search(rowid, title) VALUES (new.rowid, new.title);
END;
CREATE TRIGGER block_insert AFTER INSERT ON blocks BEGIN
    INSERT INTO block_search(rowid, plain_text) VALUES (new.rowid, new.plain_text);
END;
CREATE TRIGGER block_delete AFTER DELETE ON blocks BEGIN
    INSERT INTO block_search(block_search, rowid, plain_text) VALUES ('delete', old.rowid, old.plain_text);
END;
CREATE TRIGGER block_update AFTER UPDATE OF plain_text ON blocks WHEN old.plain_text <> new.plain_text BEGIN
    INSERT INTO block_search(block_search, rowid, plain_text) VALUES ('delete', old.rowid, old.plain_text);
    INSERT INTO block_search(rowid, plain_text) VALUES (new.rowid, new.plain_text);
END;
