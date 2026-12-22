-- Two-phase commit with max_prepared_transactions = 0, the default. The
-- enabled behaviour is in tests/clients/two_phase.py.

-- setup
DROP SCHEMA IF EXISTS w18_twophase CASCADE;
CREATE SCHEMA w18_twophase;
CREATE TABLE w18_twophase.t (i int);
SHOW max_prepared_transactions;
SELECT name, setting, context, vartype, boot_val, min_val, max_val FROM pg_settings WHERE name = 'max_prepared_transactions';
SELECT * FROM pg_prepared_xacts;
-- Disabled: the block is rolled back.
BEGIN;
INSERT INTO w18_twophase.t VALUES (1);
PREPARE TRANSACTION 'a';
SELECT count(*) FROM w18_twophase.t;
ROLLBACK;
-- The setting is looked at before the identifier.
BEGIN;
PREPARE TRANSACTION 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx';
ROLLBACK;
-- A failed block is rolled back.
BEGIN;
SELECT 1/0;
PREPARE TRANSACTION 'a';
-- Outside a block there is nothing to prepare.
PREPARE TRANSACTION 'a';
-- multi
INSERT INTO w18_twophase.t VALUES (2);
PREPARE TRANSACTION 'a';
-- end
SELECT i FROM w18_twophase.t;
COMMIT PREPARED 'a';
ROLLBACK PREPARED 'a';
BEGIN;
COMMIT PREPARED 'a';
ROLLBACK;
BEGIN;
ROLLBACK PREPARED 'a';
ROLLBACK;
BEGIN;
SELECT 1/0;
COMMIT PREPARED 'a';
ROLLBACK;
-- multi
SELECT 1;
COMMIT PREPARED 'a';
-- end
-- LISTEN is refused only after the identifier is taken.
BEGIN;
LISTEN w18;
PREPARE TRANSACTION 'a';
-- "transaction" still names a prepared statement.
PREPARE transaction AS SELECT 7;
EXECUTE transaction;
DEALLOCATE transaction;
COMMIT PREPARED;
DROP SCHEMA w18_twophase CASCADE;
