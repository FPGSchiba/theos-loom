-- Component pauses as an append-only event log, and compliance story records (spec P06 §5.7).
create table component_events (
    id bigint generated always as identity primary key,
    project text not null,
    component text not null,
    seq integer not null,                 -- 1 for the component's first event, +1 per change
    kind text not null check (kind in ('pause', 'clear')),
    cause jsonb not null,                 -- the PauseCause for a pause, the PauseKind for a clear
    status jsonb not null,                -- the ComponentStatus after the change
    actor text not null check (actor in ('loom', 'decider', 'jann')),
    idempotency_key text not null,
    at timestamptz not null default now(),
    constraint component_events_seq_key unique (project, component, seq),
    constraint component_events_idempotency_key unique (project, idempotency_key)
);

-- The current status of every component that has events; always the fold of its events.
create table component_state (
    project text not null,
    component text not null,
    status jsonb not null,
    seq integer not null,
    primary key (project, component)
);

-- The compliance stories Loom recorded for drifting components.
create table compliance_stories (
    id bigint generated always as identity primary key,
    project text not null,
    component text not null,
    kind text not null check (kind in ('files', 'settings')),
    key text not null,
    rules text[] not null,
    text text not null,
    path text,                            -- set once pushed
    blob text,                            -- the blob id Loom pushed
    opened_at timestamptz not null default now(),
    pushed_at timestamptz,
    closed text check (closed in ('passed', 'final', 'dropped')),
    closed_at timestamptz,
    dropped_in_git boolean not null default false
);

-- At most one open story per component and kind (R-o).
create unique index compliance_stories_open_key
    on compliance_stories (project, component, kind) where closed is null;
