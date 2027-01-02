-- Run records, decider calls, story pull requests and seen items (spec P05 R-h, R-q).
-- The raw stream of a run stays in run_stream_chunks (keyed by the same run id).
create table runs (
    id uuid primary key,
    project text not null,
    component text not null,
    kind text not null check (kind in ('epic', 'story')),
    key text not null,
    role text not null check (role in ('slicer', 'refiner', 'implementer')),
    attempt integer not null,
    started_at timestamptz not null,
    ended_at timestamptz,
    stop_cause jsonb,
    verdict jsonb,
    kit_ref text not null,
    kit_version text not null,
    cli_version text,
    image_id text,
    branch text not null,
    base_commit text not null,
    head_commit text,
    inputs jsonb not null,
    -- The stages after `ended_at` (spec P05 s11.4): captured, then closed. `judged` is `verdict`.
    captured_at timestamptz,
    bundle_sha256 text,                   -- of the accepted bundle: a damaged one is told by it
    closed_at timestamptz,
    build_log jsonb,                      -- the capture's dispatch log, for the next implementer
    worked boolean                        -- the worker had begun: a real assistant message came
);
create index runs_item on runs (project, kind, key, started_at);
create index runs_open on runs (started_at) where ended_at is null;

create table run_events (
    run_id uuid not null references runs (id),
    seq integer not null,
    event jsonb not null,
    at timestamptz not null default now(),
    primary key (run_id, seq)
);

create table decider_calls (
    run_id uuid not null references runs (id),
    seq integer not null,
    ask jsonb not null,
    reply jsonb,
    error text,
    head text not null,
    at timestamptz not null,
    unanswered boolean not null default false,  -- the decider could not answer (spec P05 s11.4)
    primary key (run_id, seq)
);

create table story_prs (
    repo text not null,
    number bigint not null,
    project text not null,
    story_key text not null,
    run_id uuid not null references runs (id),
    state text not null default 'open' check (state in ('open', 'merged', 'closed')),
    primary key (repo, number)
);

create table seen_items (
    project text not null,
    key text not null,
    hash text not null,
    primary key (project, key)
);

-- Loom's faults (spec P05 s11.3): a place that a step found broken. Times are Unix seconds taken
-- from the database's clock. Ended holds stay as history; at most one is open per place and kind.
create table holds (
    id bigint generated always as identity primary key,
    place text not null,                  -- `Place`'s text
    kind text not null check (kind in
        ('poll', 'intake', 'start', 'settle', 'finish', 'slicing-pr', 'pr-state')),
    what text not null,
    since bigint not null,
    tries integer not null check (tries >= 1),
    failures integer not null,            -- with the id: whether the hold is as somebody read it
    next_try bigint,                      -- null waits for a restart
    reset_known boolean not null default false, -- next_try is a rate limit's known reset
    holds_back text[] not null default '{}',
    ended_at bigint
);
create unique index holds_open on holds (place, kind) where ended_at is null;

-- What the server did last, for `loom status` (spec P05 s11.9).
create table server_status (
    project text primary key,
    started_at bigint not null,
    last_pass_at bigint not null,
    slots integer not null,
    running integer not null
);
