-- CREATE ACCESS METHOD: another name for heap.
-- setup
drop table if exists acm_t, acm_u, acm_p, acm_h;
drop materialized view if exists acm_m;
drop access method if exists acm_heap;
drop access method if exists acm_tree;
drop role if exists acm_role;
create role acm_role;

select amname, amhandler, amtype from pg_am where amname in ('heap', 'btree') order by 1;
create access method acm_heap type table handler heap_tableam_handler;
create access method acm_tree type index handler pg_catalog.bthandler;
create access method acm_heap type table handler heap_tableam_handler;
create access method heap type table handler heap_tableam_handler;
create access method acm_x type table handler bthandler;
create access method acm_x type index handler heap_tableam_handler;
create access method acm_x type table handler acm_nothing;
select amname, amhandler, amtype from pg_am where amname like 'acm%' order by 1;

create table acm_t (a int primary key, b text) using acm_heap with (fillfactor = 70);
create table acm_u (a int) using heap;
create table acm_h using acm_heap as select 1 as a;
create materialized view acm_m using acm_heap as select 1 as a;
create table acm_p (a int) partition by range (a) using acm_heap;
create table acm_p1 partition of acm_p for values from (0) to (10);
create table if not exists acm_u (a int) using acm_heap;
insert into acm_t values (1, 'one');
select * from acm_t;
alter table acm_t alter column b type varchar(10);
truncate acm_h;
select c.relname, a.amname, c.reloptions from pg_class c left join pg_am a on a.oid = c.relam
  where c.relname in ('acm_t', 'acm_u', 'acm_h', 'acm_m', 'acm_p', 'acm_p1') order by 1;
create table acm_x (a int) using acm_nothing;
create table acm_x (a int) using acm_tree;
create table acm_x (a int) using btree;

drop access method heap;
drop access method acm_nothing;
drop access method if exists acm_nothing;
drop access method acm_tree;
drop access method acm_heap;
begin;
drop access method acm_heap cascade;
select count(*) from pg_class where relname in ('acm_t', 'acm_u', 'acm_h', 'acm_m', 'acm_p', 'acm_p1');
rollback;
select count(*) from pg_class where relname in ('acm_t', 'acm_u', 'acm_h', 'acm_m', 'acm_p', 'acm_p1');

set role acm_role;
create access method acm_no type table handler heap_tableam_handler;
drop access method acm_heap;
reset role;

drop table acm_t, acm_h, acm_p;
drop materialized view acm_m;
drop access method acm_heap;
select amname from pg_am where amname like 'acm%';

-- Dropped tables no longer use the method.
create access method acm_gone type table handler heap_tableam_handler;
create schema acm_s;
create role acm_owner;
grant create on schema public to acm_owner;
create table acm_g1 (a int) using acm_gone;
create table acm_s.g2 (a int) using acm_gone;
create materialized view acm_g3 using acm_gone as select 1 as a;
create table acm_g4 (a int) partition by range (a) using acm_gone;
create table acm_g5 partition of acm_g4 for values from (0) to (1);
set role acm_owner;
create table acm_g6 (a int) using acm_gone;
reset role;
create table acm_g7 (a int);
create temp table acm_g7 (a int) using acm_gone;
create temp table acm_g8 using acm_gone as select 1 as a;
select a.amname, count(*) from pg_class c join pg_am a on a.oid = c.relam where c.relname in ('acm_g7', 'acm_g8') group by 1 order by 1;
drop table acm_g7, acm_g8;
drop table acm_g7;
create temp table acm_g9 (a int) using acm_gone;
drop access method acm_gone cascade;
select count(*) from pg_class where relname = 'acm_g9';
create access method acm_gone type table handler heap_tableam_handler;
drop table acm_g1, acm_g4;
drop materialized view acm_g3;
drop schema acm_s cascade;
drop owned by acm_owner;
drop access method acm_gone;
drop role acm_owner;

-- cleanup
drop table acm_u;
drop role acm_role;
