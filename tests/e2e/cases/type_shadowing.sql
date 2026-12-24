-- A user type named like a built-in one is hidden by it, so it is shown
-- with its schema.
-- setup
drop schema if exists w19orm_types cascade;
create schema w19orm_types;
set search_path = w19orm_types;
create domain "text" as int;
create type "date" as enum ('a');
create type w19orm_types.plain as enum ('p');
create table nc(a w19orm_types."text", b "date", c text, d w19orm_types."date"[], e plain);
select format_type(atttypid, -1) from pg_attribute where attrelid = 'nc'::regclass and attnum > 0 order by attnum;
select t.typname, pg_type_is_visible(t.oid), n.nspname from pg_type t join pg_namespace n on n.oid = t.typnamespace where typname in ('text', 'date', '_date', 'plain') order by 1, 3;
select 'w19orm_types.date'::regtype, 'date'::regtype, 'w19orm_types.text'::regtype, pg_typeof(null::w19orm_types."date");
set search_path = w19orm_types, pg_catalog;
select pg_type_is_visible('w19orm_types.date'::regtype);
reset search_path;
drop schema w19orm_types cascade;
