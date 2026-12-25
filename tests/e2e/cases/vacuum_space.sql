-- Sizes are compared, never shown: the two servers lay rows out differently.
create table vs(id int primary key, k int, v text);
create index vs_k on vs(k);
create index vs_low on vs(lower(left(v, 70)));
create index vs_part on vs(k) where k < 5;
create index vs_hash on vs using hash (k);
insert into vs select g, g % 100, repeat('x', 60) from generate_series(1, 5000) g;
insert into vs values (100001, 7, repeat('long', 8000)), (100002, null, null);
create table vs_size as select 'full' as at, pg_relation_size('vs') as heap, pg_relation_size('vs_pkey') as pkey,
  pg_relation_size('vs_k') as k;
delete from vs where id % 10 <> 0 and id <= 5000;
vacuum vs;
insert into vs select g, g % 100, repeat('y', 60) from generate_series(5001, 9500) g;
select count(*), sum(id), sum(length(v)) from vs;
-- The room that the deleted rows left was used again.
select pg_relation_size('vs') < heap * 3 / 2 from vs_size;
delete from vs where id % 10 <> 0 and id <= 9500;
create table vs_rows as select id, xmin::text as made, md5(v) as sum from vs;
vacuum full vs;
select pg_relation_size('vs') < heap / 2, pg_relation_size('vs_pkey') < pkey / 2,
  pg_relation_size('vs_k') < k / 2 from vs_size;
-- Every row is as it was, made by the transaction that made it.
select count(*) from vs;
select count(*) from vs join vs_rows r on r.id = vs.id and r.made = vs.xmin::text and r.sum is not distinct from md5(vs.v);
set enable_seqscan = off;
select count(*) from vs where id = 9500;
select count(*) from vs where k = 7;
select id from vs where k = 0 and id < 200 order by id;
select count(*) from vs where lower(left(v, 70)) = repeat('y', 60);
select count(*) from vs where k < 5;
select length(v) from vs where id = 100001;
select id from vs where k is null;
reset enable_seqscan;
-- expect: ERROR 23505
insert into vs values (100002, 1, 'again');
update vs set k = k + 1;
select count(*), sum(k) from vs;
vacuum (full, analyze) vs;
vacuum (full) vs, vs_rows;
select count(*), sum(k) from vs;
begin;
-- expect: ERROR 25001
vacuum full vs;
rollback;
-- multi
select 1; vacuum full vs;
-- end
delete from vs;
vacuum full vs;
select count(*), pg_relation_size('vs') from vs;
insert into vs values (1, 1, 'one');
select * from vs;
create materialized view vs_view as select * from vs;
vacuum full vs_view;
select * from vs_view;
drop materialized view vs_view;
drop table vs, vs_rows, vs_size;
