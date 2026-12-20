-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_info (k int PRIMARY KEY, label varchar(20), active bool DEFAULT true);

-- feature information_schema
SELECT column_name FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT column_name, ordinal_position FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT column_name, data_type, udt_name FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT column_name, is_nullable, column_default FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT column_name, character_maximum_length, numeric_precision, numeric_scale FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT column_name, is_identity, is_generated, is_updatable FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT table_catalog, table_schema, table_name, column_name FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT domain_name, collation_name, column_name FROM information_schema.columns WHERE table_schema='public' AND table_name='rg_info' ORDER BY ordinal_position;
SELECT table_name,table_type FROM information_schema.tables WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT constraint_name,column_name,ordinal_position FROM information_schema.key_column_usage WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT constraint_type,is_deferrable FROM information_schema.table_constraints WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT column_name FROM information_schema.constraint_column_usage WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1;
SELECT table_name FROM information_schema.constraint_table_usage WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1;
SELECT table_name,is_updatable FROM information_schema.views WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT grantee,privilege_type FROM information_schema.role_table_grants WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT column_name,privilege_type FROM information_schema.column_privileges WHERE table_schema='public' AND table_name='rg_info' ORDER BY 1,2;
SELECT schema_name FROM information_schema.schemata WHERE schema_name IN ('public','pg_catalog') ORDER BY 1;
SELECT sequence_name FROM information_schema.sequences WHERE sequence_name='rg_info_seq' ORDER BY 1;

-- feature base tables
DROP TABLE rg_info;
