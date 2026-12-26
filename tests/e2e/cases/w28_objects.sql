-- setup
drop view if exists w28_mv_v;
drop table if exists w28_fit, w28_held, w28_other;
drop type if exists w28_tm, w28_a3;
drop table if exists w28_row;
-- modifiers of composite fields
create type w28_tm as (v varchar(3), n numeric(5,2), c char(2));
create table w28_fit (c w28_tm, a w28_tm[]);
insert into w28_fit values (row('abcd',1.234,'x'), null);
insert into w28_fit values ('("abcdef",1,x)', null);
insert into w28_fit values (row('ab',12345,'x'), null);
insert into w28_fit values (row('ab  ',1.234,'x'), array[row('q',2.005,'y')::w28_tm]);
insert into w28_fit values (null, array[row('qqqq',1,'y')]::w28_tm[]);
select c::text, a::text from w28_fit;
select row('abcd',1.234,'xyz')::w28_tm::text;
select '(abcd,1,x)'::w28_tm;
select (row('a',1.005,'b')::w28_tm).n;
update w28_fit set c.v = 'zzzzz';
update w28_fit set c.n = 3.456;
select c::text from w28_fit where c is not null;
select attname, format_type(atttypid, atttypmod) from pg_attribute where attrelid = (select typrelid from pg_type where typname = 'w28_tm') order by attnum;
-- adding and dropping attributes of a type that a table holds
create type w28_a3 as (a int, b text);
create table w28_held (id int primary key, c w28_a3, arr w28_a3[]);
insert into w28_held values (1, row(1,'x'), array[row(2,'y')::w28_a3]), (2, null, '{}');
alter type w28_a3 add attribute d int;
select id, c::text, arr::text from w28_held order by id;
insert into w28_held values (3, row(3,'z',4), null);
alter type w28_a3 drop attribute b;
select id, c::text, arr::text from w28_held order by id;
select id from w28_held where c = row(3,4)::w28_a3;
alter type w28_a3 drop attribute a, add attribute b varchar(2);
select id, c::text, arr::text from w28_held order by id;
update w28_held set c.b = 'ok' where id = 1;
select (c).b, (c).d from w28_held where id = 1;
alter table w28_held drop column arr;
alter type w28_a3 alter attribute d type bigint;
alter type w28_a3 drop attribute nope;
alter type w28_a3 drop attribute if exists nope;
-- a stored cast to a table's row type holds the table
create table w28_row (a int);
create table w28_other (b int check ((null::w28_row) is null), c text default (null::w28_row)::text);
drop table w28_row;
drop table w28_row cascade;
insert into w28_other (b) values (1);
select b, c from w28_other;
-- comments on languages
comment on language plpgsql is 'w28 comment';
select obj_description(oid, 'pg_language') from pg_language where lanname = 'plpgsql';
comment on procedural language plpgsql is null;
select obj_description(oid, 'pg_language') from pg_language where lanname = 'plpgsql';
comment on language w28_nope is null;
-- cleanup
drop table w28_fit, w28_held, w28_other;
drop type w28_tm, w28_a3;
