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
    inputs jsonb not null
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
