-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature INSERT
CREATE TABLE rg_ins (id int PRIMARY KEY, n int NOT NULL DEFAULT 7, s varchar(4) DEFAULT 'new');
INSERT INTO rg_ins(id,n) VALUES (1,DEFAULT);
SELECT * FROM rg_ins WHERE id=1;
INSERT INTO rg_ins(id,n) VALUES (2,NULL);
SELECT * FROM rg_ins WHERE id=2;
INSERT INTO rg_ins(id,n) VALUES (3,-1);
SELECT * FROM rg_ins WHERE id=3;
INSERT INTO rg_ins(id,n) VALUES (4,1+2);
SELECT * FROM rg_ins WHERE id=4;
INSERT INTO rg_ins(id,n) VALUES (5,2147483648);
SELECT * FROM rg_ins WHERE id=5;
INSERT INTO rg_ins(id,n) VALUES (6,'33');
SELECT * FROM rg_ins WHERE id=6;
INSERT INTO rg_ins(id,n) VALUES (7,'xyz');
SELECT * FROM rg_ins WHERE id=7;
INSERT INTO rg_ins(id,n) VALUES (8,TRUE);
SELECT * FROM rg_ins WHERE id=8;
INSERT INTO rg_ins(id,n) VALUES (9,3.5);
SELECT * FROM rg_ins WHERE id=9;
INSERT INTO rg_ins(id,n) VALUES (10,2.5::float8);
SELECT * FROM rg_ins WHERE id=10;
INSERT INTO rg_ins(id,n) VALUES (11,0xff);
SELECT * FROM rg_ins WHERE id=11;
INSERT INTO rg_ins(id,n) VALUES (12,1/0);
SELECT * FROM rg_ins WHERE id=12;
INSERT INTO rg_ins DEFAULT VALUES;
INSERT INTO rg_ins VALUES (NULL,1,NULL);
INSERT INTO rg_ins VALUES (30,0,'abcde');
INSERT INTO rg_ins VALUES (31,0,'abc  ');
INSERT INTO rg_ins VALUES (32),(33),(32);
INSERT INTO rg_ins(id,id) VALUES (9,10);
INSERT INTO rg_ins(missing) VALUES (1);
INSERT INTO rg_ins VALUES (40,0,NULL,1);
INSERT INTO rg_ins(id) VALUES (50,51);
SELECT * FROM rg_ins ORDER BY id;

-- feature INSERT SELECT
INSERT INTO rg_ins SELECT 60,3,'ok';
INSERT INTO rg_ins(id) SELECT id+100 FROM rg_ins;
INSERT INTO rg_ins(id,n) SELECT id,n FROM rg_ins WHERE FALSE;
SELECT * FROM rg_ins ORDER BY id;

-- feature base tables
DROP TABLE rg_ins;
