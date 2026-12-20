-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature COPY
CREATE TABLE rg_copy (id int PRIMARY KEY,v text);
-- stdin "1\talpha\n2\t\\N\n"
COPY rg_copy FROM STDIN;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "3,\"a,b\"\n4,\"\"\n"
COPY rg_copy FROM STDIN CSV;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "id,v\n5,\"two\nlines\"\n"
COPY rg_copy FROM STDIN WITH (FORMAT CSV, HEADER);
SELECT * FROM rg_copy ORDER BY id;
-- stdin "6|nil\n7|\u00e9\n"
COPY rg_copy FROM STDIN WITH (DELIMITER '|', NULL 'nil');
SELECT * FROM rg_copy ORDER BY id;
-- stdin "8\tok\nbad\trow\n"
COPY rg_copy FROM STDIN;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "9\n"
COPY rg_copy FROM STDIN;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "10,\"open"
COPY rg_copy FROM STDIN CSV;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "11\tdup\n1\tno\n"
COPY rg_copy FROM STDIN;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "12\tback\\\\slash\n13\t\\101\n"
COPY rg_copy FROM STDIN;
SELECT * FROM rg_copy ORDER BY id;
-- stdin "14,|hi!|there|\n"
COPY rg_copy FROM STDIN WITH (FORMAT CSV, QUOTE '|', ESCAPE '!');
SELECT * FROM rg_copy ORDER BY id;
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT;
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT;
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT;
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT CSV;
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT CSV;
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT CSV;
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT WITH (FORMAT CSV, HEADER);
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT WITH (FORMAT CSV, HEADER);
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT WITH (FORMAT CSV, HEADER);
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT WITH (FORMAT CSV, FORCE_QUOTE *);
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT WITH (FORMAT CSV, FORCE_QUOTE *);
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT WITH (FORMAT CSV, FORCE_QUOTE *);
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT WITH (DELIMITER '|', NULL 'nil');
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT WITH (DELIMITER '|', NULL 'nil');
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT WITH (DELIMITER '|', NULL 'nil');
COPY (SELECT id,v FROM rg_copy ORDER BY id) TO STDOUT WITH (FORMAT CSV, QUOTE '|', ESCAPE '!');
COPY (SELECT v,id FROM rg_copy WHERE id<4 ORDER BY id) TO STDOUT WITH (FORMAT CSV, QUOTE '|', ESCAPE '!');
COPY (SELECT id FROM rg_copy WHERE FALSE) TO STDOUT WITH (FORMAT CSV, QUOTE '|', ESCAPE '!');

-- feature base tables
DROP TABLE rg_copy;
