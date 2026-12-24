-- DROP EXTENSION ... CASCADE drops what uses the extension.
-- setup
drop table if exists dxt_t, dxt_u cascade;
drop extension if exists citext, pg_trgm cascade;
create extension citext;
create extension pg_trgm;
create table dxt_t (id int primary key, name citext, plain text, score real default similarity('a', 'b'),
  check (similarity(plain, 'x') >= 0));
create view dxt_v as select name from dxt_t;
create view dxt_w as select * from dxt_v;
create index dxt_i on dxt_t using gin (plain gin_trgm_ops);
create table dxt_u (a int, b citext primary key);
create function dxt_f(x citext) returns int language sql as 'select 1';
insert into dxt_t (id, name, plain) values (1, 'A', 'x');

drop extension citext;
drop extension pg_trgm;
begin;
drop extension pg_trgm cascade;
select indexname from pg_indexes where tablename = 'dxt_t' order by 1;
select column_name, column_default from information_schema.columns where table_name = 'dxt_t' order by ordinal_position;
select count(*) from pg_constraint where conrelid = 'dxt_t'::regclass and contype = 'c';
rollback;
drop extension citext cascade;
select column_name from information_schema.columns where table_name in ('dxt_t', 'dxt_u') order by table_name, ordinal_position;
select count(*) from pg_class where relname in ('dxt_v', 'dxt_w', 'dxt_u_pkey');
select count(*) from pg_proc where proname = 'dxt_f';
select * from dxt_t;
drop extension citext;
drop extension if exists citext cascade;
drop extension pg_trgm cascade;
select * from dxt_t;

-- Names that need quotes, a schema outside the path, and user types.
drop schema if exists "Dxs" cascade;
create schema "Dxs";
create type "Dxs"."My Enum" as enum ('a');
create extension citext;
create function "Dxs"."Odd Name"(x citext, y "Dxs"."My Enum") returns int language sql as 'select 1';
drop extension citext cascade;
select count(*) from pg_proc where proname in ('Odd Name', 'dxt_p');
create extension citext;
create procedure dxt_p(x citext[], y "Dxs"."My Enum") language sql as 'select 1';
drop extension citext cascade;
select count(*) from pg_proc where proname in ('Odd Name', 'dxt_p');
create extension citext;
create domain "Dxs"."D om" as citext;
drop extension citext cascade;
select count(*) from pg_type where typname = 'D om';
create extension citext;
create type "Dxs"."C t" as ("F 1" citext, g int);
drop extension citext cascade;
select attname from pg_attribute a join pg_type t on t.typrelid = a.attrelid where t.typname = 'C t' and attnum > 0 and not attisdropped;
create extension citext;
create table "Dxs"."T b" (id int, "C 1" citext);
drop extension citext cascade;
select attname from pg_attribute where attrelid = '"Dxs"."T b"'::regclass and attnum > 0 and not attisdropped;
create extension citext;
create view "Dxs"."V w" as select 'a'::citext as c;
drop extension citext cascade;
select count(*) from pg_views where viewname = 'V w';
drop schema "Dxs" cascade;

-- cleanup
drop table dxt_t, dxt_u;
