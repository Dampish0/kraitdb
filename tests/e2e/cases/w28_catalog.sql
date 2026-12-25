-- setup
drop materialized view if exists w28_mv;
drop view if exists w28_v;
drop table if exists w28_base;
-- information_schema leaves materialized views out
create table w28_base (a int);
create materialized view w28_mv as select a from w28_base;
create view w28_v as select a from w28_base;
select table_name::text, column_name::text from information_schema.columns where table_name like 'w28\_%' order by 1, 2;
select table_name::text from information_schema.tables where table_name like 'w28\_%' order by 1;
select distinct table_name::text from information_schema.table_privileges where table_name like 'w28\_%' order by 1;
select distinct table_name::text from information_schema.column_privileges where table_name like 'w28\_%' order by 1;
-- precision above six is reduced with a warning
select time(7) '01:02:03.1234567';
select '2020-01-01 01:02:03.1234567'::timestamp(7);
select '1 sec'::interval(7);
select '2020-01-01 00:00:00+00'::timestamptz(8);
select current_timestamp(7) is not null;
create table w28_prec (a timestamp(6), b interval(3));
select format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'w28_prec'::regclass and attnum > 0 order by attnum;
-- cleanup
drop table w28_prec;
drop view w28_v;
drop materialized view w28_mv;
drop table w28_base;
-- oid, name and reg* values keep their types beside others
create table w28_o (o oid, n name, r regclass, i int);
insert into w28_o values (1, 'n', 'pg_class', 2);
select case when true then o else 1 end, coalesce(i, o), greatest(o, 1), nullif(o, 1), array[o, 1] from w28_o;
select case when true then n else 'x' end, coalesce(n, 'x'::text), greatest('x', n), array[n, 'x'] from w28_o;
select coalesce(r, o), coalesce(o, r), coalesce(i, r) from w28_o;
select array_agg(n), array_agg(r), array(select n from w28_o) from w28_o;
prepare w28_q as select coalesce($1, 1::oid);
execute w28_q(5);
deallocate w28_q;
drop table w28_o;
-- NULL of a pseudo-type
select null::anyarray;
select null::anyelement, null::"any";
select null::record;
select null::cstring;
select null::anyarray is null, null::anyarray::text, pg_typeof(null::anyarray);
-- the current database may be named in a function body
create table w28_body (a int);
do $do$ begin execute format($f$create function w28_f() returns bigint language sql as 'select count(*) from %I.public.w28_body'$f$, current_database()); execute format($f$create function w28_g() returns int language plpgsql as 'begin return (select count(*) from %I.public.w28_body); end'$f$, current_database()); end $do$;
select w28_f(), w28_g();
drop function w28_f, w28_g;
drop table w28_body;
