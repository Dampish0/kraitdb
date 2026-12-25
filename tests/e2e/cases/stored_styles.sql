-- Stored literals are shown in the styles of the session that asks.
create table ss_t(id int, a interval default 'P3Y', b timestamptz default '2020-01-02 03:04:05+00', c date default '2020-01-02', d interval default '3 years'::interval, e interval[] default '{P3Y,NULL}', f timestamp default '2020-01-02 03:04:05', g time default '03:04', h bytea default '\x0102', i text default 'P3Y', check (a > '1 day'));
create view ss_v as select '1 day'::interval as x, date '2020-02-03' as y, '\x01'::bytea as z, a from ss_t where a > '2 days' and c > '2020-01-05';
create index ss_i on ss_t(id) where c > '2020-01-05';
select attname, pg_get_expr(adbin, adrelid) from pg_attrdef join pg_attribute on attrelid = adrelid and attnum = adnum where adrelid = 'ss_t'::regclass order by attnum;
set timezone = 'America/New_York';
set intervalstyle = 'iso_8601';
set datestyle = 'sql, dmy';
set bytea_output = 'escape';
select attname, pg_get_expr(adbin, adrelid) from pg_attrdef join pg_attribute on attrelid = adrelid and attnum = adnum where adrelid = 'ss_t'::regclass order by attnum;
select column_name, column_default from information_schema.columns where table_name = 'ss_t' order by ordinal_position;
select pg_get_viewdef('ss_v');
select pg_get_constraintdef(oid) from pg_constraint where conrelid = 'ss_t'::regclass;
select pg_get_indexdef('ss_i'::regclass);
-- What was stored keeps its meaning.
insert into ss_t(id) values (1);
select a, c, f, h from ss_t;
set intervalstyle = 'sql_standard';
set datestyle = 'german';
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'ss_t'::regclass order by adnum;
reset intervalstyle;
reset datestyle;
reset timezone;
reset bytea_output;
select a, c, f, h from ss_t;
select pg_get_viewdef('ss_v');
drop table ss_t cascade;
