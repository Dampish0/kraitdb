-- A search configuration or dictionary beside a number is its OID.
select c.cfgname from pg_ts_config c where c.oid = 'simple'::regconfig;
select c.cfgname from pg_ts_config c where 'english'::regconfig = c.oid;
select d.dictname from pg_ts_dict d where d.oid = 'simple'::regdictionary;
select 'simple'::regconfig = 3748::oid, 'simple'::regconfig <> 3748::int, 'simple'::regdictionary = 3765::bigint, 'simple'::regdictionary > 3765::oid;
select 'simple'::regconfig = 'simple'::regconfig, 'simple'::regconfig = 'english'::regconfig;
select 'simple'::regconfig::oid, 'simple'::regdictionary::oid, 'simple'::regconfig::int8, 'simple'::regconfig::int4;
select 'simple'::regconfig = 'x'::text;
select obj_description('simple'::regconfig, 'pg_ts_config'), obj_description('simple'::regdictionary, 'pg_ts_dict');
select count(*) from pg_ts_config_map where mapcfg = 'simple'::regconfig and mapdict = 'simple'::regdictionary;
-- Names with too many parts.
select * from a.b.c.d;
create table a.b.c.d.e(i int);
insert into a.b.c.d values (1);
create view a.b.c.d as select 1;
alter table a.b.c.d add x int;
truncate a.b.c.d;
-- Several schemas are dropped with one notice, or one error.
create schema so_a;
create schema so_b;
create schema so_c;
create table so_a.t(i int);
create table so_b.t(i int);
create table so_b.u(i int);
drop schema so_c, so_a;
drop schema so_a, so_b, so_c cascade;
select nspname from pg_namespace where nspname like 'so\__';
