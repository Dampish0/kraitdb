-- pg_hba_file_rules: columns and who may read it.
select attname, format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'pg_catalog.pg_hba_file_rules'::regclass and attnum > 0 order by attnum;
select count(*) from pg_hba_file_rules where error is not null;
drop role if exists w22_hba_user;
create role w22_hba_user;
set role w22_hba_user;
select * from pg_hba_file_rules;
reset role;
drop role w22_hba_user;
