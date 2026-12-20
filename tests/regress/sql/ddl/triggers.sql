-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_tr (id int PRIMARY KEY, v int);

-- feature triggers
CREATE FUNCTION rg_bump() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.v := coalesce(NEW.v,0)+1; RETURN NEW; END $$;
CREATE TRIGGER rg_before BEFORE INSERT ON rg_tr FOR EACH ROW EXECUTE FUNCTION rg_bump();
INSERT INTO rg_tr VALUES (1,5);
UPDATE rg_tr SET v=v+1;
SELECT * FROM rg_tr ORDER BY id;
ALTER TABLE rg_tr DISABLE TRIGGER rg_before;
ALTER TABLE rg_tr ENABLE TRIGGER rg_before;
DROP TRIGGER rg_before ON rg_tr;
DELETE FROM rg_tr;
CREATE TRIGGER rg_before BEFORE UPDATE ON rg_tr FOR EACH ROW EXECUTE FUNCTION rg_bump();
INSERT INTO rg_tr VALUES (1,5);
UPDATE rg_tr SET v=v+1;
SELECT * FROM rg_tr ORDER BY id;
ALTER TABLE rg_tr DISABLE TRIGGER rg_before;
ALTER TABLE rg_tr ENABLE TRIGGER rg_before;
DROP TRIGGER rg_before ON rg_tr;
DELETE FROM rg_tr;
CREATE TRIGGER rg_before BEFORE INSERT OR UPDATE ON rg_tr FOR EACH ROW EXECUTE FUNCTION rg_bump();
INSERT INTO rg_tr VALUES (1,5);
UPDATE rg_tr SET v=v+1;
SELECT * FROM rg_tr ORDER BY id;
ALTER TABLE rg_tr DISABLE TRIGGER rg_before;
ALTER TABLE rg_tr ENABLE TRIGGER rg_before;
DROP TRIGGER rg_before ON rg_tr;
DELETE FROM rg_tr;
DROP FUNCTION rg_bump();

-- feature base tables
DROP TABLE rg_tr;
