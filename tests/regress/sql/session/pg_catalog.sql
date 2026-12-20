-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_cat (id int PRIMARY KEY,n varchar(7),flag boolean DEFAULT false);

-- feature relation catalogs
SELECT relname FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,relkind FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,relpersistence,relhasindex FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,relnatts,relchecks FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,relispartition,relrowsecurity FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,pg_catalog.pg_get_userbyid(relowner) FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT relname,pg_catalog.pg_table_is_visible(oid) FROM pg_catalog.pg_class WHERE relname IN ('rg_cat','rg_cat_pkey') ORDER BY relname;
SELECT attname FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attnum,attname FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attname,attnotnull,atthasdef FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attname,atttypid::regtype::text FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attname,attlen,atttypmod FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attname,attidentity,attgenerated FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT attname,format_type(atttypid,atttypmod) FROM pg_catalog.pg_attribute WHERE attrelid='rg_cat'::regclass AND attnum>0 AND NOT attisdropped ORDER BY attnum;
SELECT nspname FROM pg_namespace WHERE nspname IN ('public','pg_catalog','information_schema') ORDER BY 1;
SELECT nspname,pg_get_userbyid(nspowner) FROM pg_namespace WHERE nspname IN ('public','pg_catalog','information_schema') ORDER BY 1;
SELECT nspname,has_schema_privilege(oid,'USAGE') FROM pg_namespace WHERE nspname IN ('public','pg_catalog','information_schema') ORDER BY 1;
SELECT tablename,tableowner FROM pg_tables WHERE tablename='rg_cat' ORDER BY 1;
SELECT indexname,indexdef FROM pg_indexes WHERE tablename='rg_cat' ORDER BY 1;
SELECT conname,contype FROM pg_constraint WHERE conrelid='rg_cat'::regclass ORDER BY 1;
SELECT attname FROM pg_attribute WHERE attnum>0 AND attrelid=(SELECT oid FROM pg_class WHERE relname='rg_cat') ORDER BY attnum;

-- feature type catalogs
SELECT typname FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;
SELECT typname,typtype,typcategory FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;
SELECT typname,typlen,typbyval FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;
SELECT typname,typdelim,typalign FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;
SELECT typname,typstorage,typisdefined FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;
SELECT typname,format_type(oid,NULL) FROM pg_catalog.pg_type WHERE typname IN ('bool','int2','int4','int8','float4','float8','numeric','varchar','jsonb','uuid') ORDER BY typname;

-- feature base tables
DROP TABLE rg_cat;
