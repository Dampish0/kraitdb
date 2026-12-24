-- client_encoding and the conversion functions.
-- setup
drop table if exists enc_t;
create table enc_t (id int primary key, t text);
insert into enc_t values (1, 'plain'), (2, U&'\00E9t\00E9'), (3, U&'\20AC');

-- the conversion functions
select convert_to(U&'\00E9', 'latin1'), convert_to(U&'\00E9', 'ISO_8859_1'), convert_to(U&'\00E9', 'utf-8'), convert_to(U&'\00E9', 'SQL_ASCII');
select convert_from('\xe9'::bytea, 'latin1'), convert_from('\xc3a9'::bytea, 'unicode'), convert_from('\x80ff'::bytea, 'ISO88591');
select convert('\xc3a9'::bytea, 'UTF8', 'LATIN1'), convert('\xe9'::bytea, 'latin1', 'utf8'), convert('\xe9'::bytea, 'latin1', 'sql_ascii');
select convert('\xe9'::bytea, 'latin1', 'latin1'), convert('\xc3a9'::bytea, 'sql_ascii', 'utf8');
select convert_to(U&'\0100', 'latin1');
select convert_to(U&'\20AC', 'latin1');
select convert_from('\xe9'::bytea, 'utf8');
select convert_from('\x00'::bytea, 'latin1');
select convert('\x00'::bytea, 'latin1', 'utf8');
select convert('\xe9'::bytea, 'sql_ascii', 'utf8');
select convert_to('a', 'nosuch');
select convert_from('a'::bytea, 'nosuch');
select convert('a'::bytea, 'nosuch', 'utf8');
select convert('a'::bytea, 'utf8', 'nosuch');
select convert(null::bytea, 'nosuch', 'utf8');
select pg_client_encoding(), pg_encoding_to_char(8), pg_char_to_encoding('latin1'), pg_char_to_encoding('UTF8'), pg_char_to_encoding('sql_ascii'), pg_char_to_encoding('nosuch');

-- the setting's spellings
set client_encoding = 'iso_8859_1';
show client_encoding;
set client_encoding to utf_8;
show client_encoding;
set names 'latin-1';
select current_setting('client_encoding'), pg_client_encoding();
set client_encoding to 'sqlascii';
show client_encoding;
set client_encoding = default;
show client_encoding;
set client_encoding = 'nope';
select set_config('client_encoding', 'ISO88591', false), pg_client_encoding();
reset client_encoding;
show client_encoding;
begin;
set local client_encoding = 'latin1';
show client_encoding;
rollback;
show client_encoding;

-- a LATIN1 session: this client's UTF8 bytes are read as LATIN1 and come back the same
set client_encoding = 'latin1';
select length('plain'), length('é'), octet_length('é');
select 'é' as "é";
select id, length(t) from enc_t order by id;
select t from enc_t where id = 1;
select U&'\20AC';
select 1 as U&"\20AC";
select t from enc_t where id = 3;
select t from enc_t where id in (1, 3) order by id;
select * from U&"\20AC";
do $$begin raise notice 'x %', chr(8364); end$$;
do $$begin raise exception 'x %', chr(8364); end$$;
begin;
update enc_t set t = 'changed' where id = 1;
select U&'\20AC';
select 1;
rollback;
insert into enc_t values (4, chr(8364)) returning t;
select count(*) from enc_t;

-- SQL_ASCII passes UTF8 both ways
set client_encoding = 'sql_ascii';
select U&'\20AC', length('é'), pg_client_encoding();
reset client_encoding;

-- cleanup
drop table enc_t;
