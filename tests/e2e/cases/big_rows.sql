-- Rows that are longer than a page.
-- setup
drop schema if exists big_rows cascade;
create schema big_rows;
set search_path = big_rows;
create table big_t(id int primary key, a text, b bytea, n int);
-- the lengths around one page, and far beyond
insert into big_t values (1, repeat('x', 8100), null, 1), (2, repeat('y', 8160), null, 2),
  (3, repeat('z', 20000), null, 3), (4, (select string_agg(i::text, ',') from generate_series(1, 40000) i), null, 4),
  (5, repeat('q', 1000000), null, 5), (6, 'short', decode(repeat('00ff7a', 30000), 'hex'), 6);
select id, length(a), md5(a), length(b), md5(b), n from big_t order by id;
select id, left(a, 12), right(a, 12) from big_t where id = 4;
select count(*), sum(length(a)) from big_t;
select id from big_t where a = repeat('z', 20000) order by id;
select count(*) from big_t where ctid in (select ctid from big_t);
select id, length(a) from big_t where ctid = (select ctid from big_t where id = 4);
-- long to short, short to long, and a change beside the long value
update big_t set a = 'tiny' where id = 3 returning id, length(a);
update big_t set a = repeat('grown ', 9000) where id = 3 returning id, length(a), md5(a);
update big_t set n = n + 10 where id in (4, 5) returning id, n, md5(a);
update big_t set a = a || a where id = 1 returning id, length(a), md5(a);
delete from big_t where id = 2 returning id, length(a), md5(a);
select id, length(a), md5(a), n from big_t order by id;
-- savepoints and rollback
begin;
update big_t set a = repeat('r', 70000) where id = 4;
savepoint s;
delete from big_t where id = 5;
update big_t set a = 'gone' where id = 4;
insert into big_t values (7, repeat('s', 50000), null, 7);
rollback to s;
select id, length(a), md5(a) from big_t order by id;
rollback;
select id, length(a), md5(a), n from big_t order by id;
-- through an index
create index big_t_n on big_t(n);
set enable_seqscan = off;
select id, length(a) from big_t where n >= 6 order by n;
select id, length(a) from big_t where id = 5;
reset enable_seqscan;
-- a key too long for an index leaves no row behind
create table big_key(a text);
create index big_key_a on big_key(a);
do $$ begin insert into big_key values ((select string_agg(md5(i::text), '') from generate_series(1, 1000) i)); exception when program_limit_exceeded then raise notice 'refused %', sqlstate; end $$;
do $$ begin update big_t set a = 'x' where id = 1; insert into big_t values (4, repeat('d', 30000), null, 0); exception when unique_violation then raise notice 'refused %', sqlstate; end $$;
insert into big_t values (4, repeat('d', 30000), null, 0);
select count(*) from big_key;
select id, length(a) from big_t order by id;
-- constraints, defaults and rewrites
alter table big_t add column c int default 8;
alter table big_t alter column n type bigint;
alter table big_t add column d float8 default random();
alter table big_t drop column d;
select id, length(a), md5(a), length(b), n, c from big_t order by id;
-- long values in other types
create table big_o(id int, t text[], j jsonb);
insert into big_o select 1, array_agg(md5(i::text)), jsonb_build_object('k', repeat('v', 30000)) from generate_series(1, 2000) i;
select id, array_length(t, 1), t[2000], length(j ->> 'k') from big_o;
analyze big_o;
select attname, null_frac, n_distinct from pg_stats where schemaname = 'big_rows' and tablename = 'big_o' order by attname;
-- a temporary table
create temporary table big_temp(a text);
insert into big_temp values (repeat('t', 100000));
select length(a), md5(a) from big_temp;
-- many rows of a page and more
create table big_many(id int, a text);
insert into big_many select i, repeat(md5(i::text), 640) from generate_series(1, 200) i;
select count(*), sum(length(a)), md5(string_agg(md5(a), '' order by id)) from big_many;
update big_many set a = a || '!' where id % 3 = 0;
delete from big_many where id % 5 = 0;
select count(*), sum(length(a)), md5(string_agg(md5(a), '' order by id)) from big_many;
truncate big_many;
select count(*) from big_many;
-- cleanup
drop schema big_rows cascade;
