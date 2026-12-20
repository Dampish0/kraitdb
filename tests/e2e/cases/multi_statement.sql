-- Several statements in one Query message, and empty queries.

-- setup
DROP TABLE IF EXISTS ms_t;

-- Each statement gets its own result.
-- multi
SELECT 1 AS a; SELECT 'two' AS b, 2 AS c; SELECT 3 AS d
-- end

-- A trailing semicolon, extra semicolons and whitespace add no results.
-- multi
SELECT 1 AS x;;; SELECT 2 AS y;  ;
-- end

-- DDL and DML mixed in one message.
-- multi
CREATE TABLE ms_t (id int PRIMARY KEY, v text);
INSERT INTO ms_t VALUES (1, 'a'), (2, 'b');
UPDATE ms_t SET v = 'B' WHERE id = 2;
SELECT * FROM ms_t ORDER BY id;
DELETE FROM ms_t WHERE id = 1;
SELECT count(*) FROM ms_t;
-- end

-- An error stops the rest of the message: the final SELECT never runs.
-- multi
SELECT 'before' AS step; SELECT 1 / 0; SELECT 'after' AS step;
-- end

-- multi
SELECT nope; SELECT 'skipped' AS step;
-- end

-- multi
SELECT 'ok' AS step; SELEC 'syntax error anywhere'; SELECT 'skipped' AS step;
-- end

-- The session is fine afterwards.
SELECT 'still alive' AS step;

-- In PostgreSQL the statements of one Query message form an implicit
-- transaction: when a later one fails, earlier changes in the same message
-- are rolled back too. Row 3 is inserted, then the duplicate key fails, and
-- row 3 is gone again.
-- multi
INSERT INTO ms_t VALUES (3, 'c'); INSERT INTO ms_t VALUES (2, 'dup'); SELECT 'skipped' AS step;
-- end
SELECT * FROM ms_t ORDER BY id;

-- multi
UPDATE ms_t SET v = 'changed'; SELECT 1 / 0;
-- end
SELECT * FROM ms_t ORDER BY id;

-- multi
DELETE FROM ms_t; SELECT nope FROM ms_t;
-- end
SELECT * FROM ms_t ORDER BY id;

-- A message where everything succeeds keeps all its changes.
-- multi
INSERT INTO ms_t VALUES (4, 'd'); UPDATE ms_t SET v = v || '!' WHERE id = 4;
-- end
SELECT * FROM ms_t ORDER BY id;

-- Comments around and between statements.
-- multi
-- leading comment
SELECT 1 AS one; /* between */ SELECT 2 AS two; -- trailing comment
-- end

-- Empty queries: the empty string, only whitespace, only a semicolon,
-- only comments. Each gives EmptyQueryResponse.
-- multi
-- end
-- multi
   
-- end
;
-- multi
;;
-- end
-- multi
-- just a comment
-- end
-- multi
/* just a block comment */
-- end
-- multi
/* comment */ ; -- and another
-- end

DROP TABLE ms_t;
