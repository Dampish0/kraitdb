-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_sqlalchemy (id int PRIMARY KEY,label varchar(64) NOT NULL, flag boolean DEFAULT false);

-- feature session identity
SELECT pg_catalog.version();
SELECT current_schema();

-- feature session settings
SHOW transaction isolation level;
SHOW standard_conforming_strings;

-- feature relation catalogs
SELECT c.relname FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
WHERE c.relkind IN ('r','p') AND pg_catalog.pg_table_is_visible(c.oid) AND n.nspname <> 'pg_catalog' AND c.relname='rg_sqlalchemy' ORDER BY 1;
SELECT a.attname,pg_catalog.format_type(a.atttypid,a.atttypmod),a.attnotnull,
pg_catalog.pg_get_expr(d.adbin,d.adrelid),a.attidentity,a.attgenerated
FROM pg_catalog.pg_attribute a LEFT JOIN pg_catalog.pg_attrdef d ON a.attrelid=d.adrelid AND a.attnum=d.adnum
WHERE a.attrelid='rg_sqlalchemy'::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum;
SELECT c.conname,pg_catalog.pg_get_constraintdef(c.oid,true),c.contype
FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_class r ON r.oid=c.conrelid WHERE r.relname='rg_sqlalchemy' ORDER BY 1;
SELECT c.relname,n.nspname FROM pg_class c JOIN pg_namespace n ON c.relnamespace=n.oid WHERE c.relname='rg_sqlalchemy' ORDER BY 2,1;
SELECT i.relname,ix.indisunique,ix.indisprimary,pg_get_indexdef(ix.indexrelid) FROM pg_class i JOIN pg_index ix ON i.oid=ix.indexrelid WHERE ix.indrelid='rg_sqlalchemy'::regclass ORDER BY i.relname;
SELECT conname,pg_get_constraintdef(oid,true) FROM pg_constraint WHERE conrelid='rg_sqlalchemy'::regclass ORDER BY 1;
SELECT attname,format_type(atttypid,atttypmod) FROM pg_attribute WHERE attrelid='rg_sqlalchemy'::regclass AND attnum>0 ORDER BY attnum;
SELECT obj_description('rg_sqlalchemy'::regclass,'pg_class');
SELECT col_description('rg_sqlalchemy'::regclass,2);
SELECT has_table_privilege('rg_sqlalchemy','SELECT');
SELECT has_table_privilege(current_user,'rg_sqlalchemy','INSERT');
SELECT pg_get_indexdef('rg_sqlalchemy_pkey'::regclass);
SELECT to_regclass('public.rg_sqlalchemy')::text;

-- feature catalog functions
SELECT format_type(23,NULL);
SELECT format_type(1043,68);
SELECT has_schema_privilege('public','USAGE');
SELECT pg_is_in_recovery();

-- feature base tables
DROP TABLE rg_sqlalchemy;
