-- User functions in defaults, checks, generated columns, indexes, domains and
-- policies keep the function they were defined with.
-- setup
drop schema if exists sf cascade;
-- setup
drop role if exists sf_user;
create schema sf;
set search_path=sf;
create function slug(t text) returns text language sql immutable as $$ select lower(replace(t,' ','-')) $$;
create function positive(n int) returns boolean language plpgsql immutable as $$ begin return n > 0; end $$;
create function next_code() returns text language plpgsql as $$ begin return 'code-' || nextval('sf.codes'); end $$;
create function vol(t text) returns text language plpgsql as $$ begin return t; end $$;
create function stab(t text) returns text language plpgsql stable as $$ begin return t; end $$;
create function total(variadic n int[]) returns int language sql immutable as $$ select sum(x)::int from unnest(n) x $$;
create function dflt(a int, b int default 5) returns int language sql immutable as $$ select a*b $$;
create sequence codes;
create table item(id serial primary key, code text default next_code(), name text not null, qty int check (positive(qty)), slugged text generated always as (slug(name)) stored, t int default total(1,2,3), d int default sf.dflt(4,2));
insert into item(name,qty) values ('Red Shoe',1),('Blue Hat',2);
select * from item order by id;
insert into item(name,qty) values ('Bad',-1);
insert into item(name,qty) values ('Bad',0) returning *;
create unique index item_slug on item (slug(name));
create index on item (slug(code)) where positive(qty);
create index on item (total(id,qty));
insert into item(name,qty) values ('red shoe',3);
insert into item(name,qty) values ('red shoe',3) on conflict (slug(name)) do update set qty=item.qty+excluded.qty returning id,qty,slugged;
insert into item(name,qty) values ('red shoe',3) on conflict (sf.slug(name)) do nothing;
insert into item(name,qty) values ('red shoe',3) on conflict (vol(name)) do nothing;
create index on item (vol(name));
create index on item (stab(name));
create index on item (name) where vol(name)='x';
alter table item add column g text generated always as (vol(name)) stored;
alter table item add column g text generated always as (stab(name)) stored;
-- expect: ERROR 42883
alter table item add column nope int default missing(3);
-- expect: ERROR 42883
alter table item add constraint c2 check (missing(qty));
-- expect: ERROR 42883
alter table item add constraint c3 check (slug(qty));
-- expect: ERROR 42804
alter table item add constraint c4 check (slug(name));
alter table item add constraint c6 check (vol(name) <> 'Red Shoe');
update item set name='Green Shoe' where id=1 returning *;
delete from item where id=2 returning *;
select pg_get_constraintdef(oid) from pg_constraint where conrelid='item'::regclass order by conname;
select indexdef from pg_indexes where tablename='item' order by indexname;
select column_name,column_default,generation_expression from information_schema.columns where table_schema='sf' and table_name='item' order by ordinal_position;
set search_path=public;
select indexdef from pg_indexes where tablename='item' and schemaname='sf' order by indexname;
select column_name,column_default,generation_expression from information_schema.columns where table_schema='sf' and table_name='item' order by ordinal_position;
select pg_get_constraintdef(oid) from pg_constraint where conrelid='sf.item'::regclass order by conname;
insert into sf.item(name,qty) values ('Far Away',9) returning *;
set search_path=sf;
create function slug(t varchar) returns text language sql immutable as $$ select 'other'::text $$;
insert into item(name,qty) values ('Over Load',9) returning *;
create domain pos as int check (positive(value));
create domain coded as text default next_code() check (sf.slug(value) is distinct from sf.slug('bad'));
create table dom(p pos, c coded);
insert into dom(p) values (1) returning *;
insert into dom(p) values (-1);
insert into dom(p,c) values (1,'BAD');
select 5::pos, (-5)::pos;
alter domain pos add constraint small check (dflt(value,1) < 100);
select 200::pos;
create table many(id int);
insert into many select g from generate_series(1,500) g;
create index many_i on many (dflt(id,3));
analyze many;
set enable_seqscan=off;
select * from many where dflt(id,3)=30;
reset enable_seqscan;
alter table item alter column t set default total(5,6);
alter table item alter column t set default total(variadic array[7,8]);
insert into item(name,qty) values ('Var',1) returning t;
select column_default from information_schema.columns where table_schema='sf' and table_name='item' and column_name in ('t','d') order by 1;
create or replace function slug(t text) returns text language sql immutable as $$ select upper(t) $$;
insert into item(name,qty) values ('After Replace',9) returning slugged;
create policy p on item using (positive(qty));
create policy q on item for insert with check (vol(name) is not null);
select policyname,qual,with_check from pg_policies where tablename='item' order by 1;
-- A policy's function runs for the rows and is found whatever the path is.
create role sf_user;
grant usage on schema sf to sf_user;
grant select,insert,update on item to sf_user;
grant usage on all sequences in schema sf to sf_user;
alter table item enable row level security;
insert into item(name,qty) values ('No Quantity',null);
set role sf_user;
set search_path=public;
select name,qty from sf.item order by id;
insert into sf.item(name,qty) values ('By User',4) returning name,qty;
update sf.item set qty=qty+1 where name='By User' returning qty;
reset role;
set search_path=sf;
-- setup
drop schema sf cascade;
-- setup
drop role sf_user;
