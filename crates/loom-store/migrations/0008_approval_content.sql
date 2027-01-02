-- Approvals are bound to the document's content (decision 0058, spec 10.5): a call stores the
-- story it is about, the sha-256 Loom computed of the document's bytes, the bytes, and the
-- builder-check answer the worker's shim sent (the worker's claim). The clone's head is no
-- longer read per call.
-- A call without `document_sha256` (every row from before this migration) never counts as an
-- approval.
alter table decider_calls drop column head;
alter table decider_calls add column story text not null default '';
alter table decider_calls add column document_sha256 text;
alter table decider_calls add column document bytea;
alter table decider_calls add column builder_check text;
