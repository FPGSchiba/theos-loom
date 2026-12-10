-- The decider's verdicts, kept in PostgreSQL (T6; spec P05 R-b, R-o, R-q, R-w).
-- An intake verdict belongs to the content it judged: the same item with other content has none.
create table intake_verdicts (
    project text not null,
    kind text not null check (kind in ('epic', 'story')),
    key text not null,
    content_hash text not null,
    verdict jsonb not null,
    at timestamptz not null default now(),
    primary key (project, kind, key, content_hash)
);

-- The verdict on a slicing pull request, and the commit of Loom's own merge of it, which the
-- poller does not take as a change by Jann (R-o, R-q).
create table slicing_verdicts (
    repo text not null,
    number bigint not null,
    verdict jsonb not null,
    merge_commit text,
    at timestamptz not null default now(),
    primary key (repo, number)
);
