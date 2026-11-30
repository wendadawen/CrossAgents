-- Context windows the CLI reported, per plugin + account + model, so a new session starts
-- with the real window instead of a guess from the model's name.
CREATE TABLE context_windows (
    plugin TEXT NOT NULL, account TEXT NOT NULL, model TEXT NOT NULL,
    size INTEGER NOT NULL, observed_at TEXT NOT NULL,
    PRIMARY KEY (plugin, account, model)
);
