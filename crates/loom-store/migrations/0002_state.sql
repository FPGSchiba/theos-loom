-- The state of epics and stories as an append-only event log (spec P02 §5.4).
create table state_events (
    id bigint generated always as identity primary key,
    project text not null,
    kind text not null check (kind in ('epic', 'story')),
    key text not null,
    seq integer not null,                 -- 1 for the item's first event, +1 per move
    component text not null,
    epic_key text,                        -- stories only; null for backlog stories
    from_state text,                      -- null on the first event
    from_blocked_from text,               -- set when from_state is 'blocked'
    to_state text not null,
    blocked_from text,                    -- set when to_state is 'blocked'
    actor text not null check (actor in ('loom', 'decider', 'jann')),
    cause jsonb not null,
    idempotency_key text not null,
    at timestamptz not null default now(),
    constraint state_events_seq_key unique (project, kind, key, seq),
    constraint state_events_idempotency_key unique (project, idempotency_key)
);

-- The current state of every item; always the fold of its events.
create table current_state (
    project text not null,
    kind text not null,
    key text not null,
    component text not null,
    epic_key text,
    state text not null,
    blocked_from text,
    seq integer not null,
    primary key (project, kind, key)
);
