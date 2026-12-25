-- unaccent and fuzzystrmatch.
-- setup
DROP TABLE IF EXISTS xt_t;
-- setup
DROP EXTENSION IF EXISTS unaccent CASCADE;
-- setup
DROP EXTENSION IF EXISTS fuzzystrmatch CASCADE;
SELECT unaccent('é');
SELECT soundex('a');
CREATE EXTENSION unaccent;
CREATE EXTENSION fuzzystrmatch;
SELECT unaccent('Hôtel de la Crème brûlée, Ærøskøbing, Straße, ﬁn, Œuvre, ½ © ® « x » ‘q’ “w” — … ×÷±');
SELECT unaccent('plain text'), unaccent(''), unaccent(NULL) IS NULL, unaccent(E'e\u0301'), unaccent('Ĳ ŉ Ǆ Ⅻ ㎒ Ａｂｃ');
SELECT unaccent('unaccent', 'ÀÉÎÕÜ'), unaccent('public.unaccent', 'ñ');
SELECT unaccent('nosuch', 'ñ');
SELECT w, soundex(w), metaphone(w, 16), dmetaphone(w), dmetaphone_alt(w) FROM unnest(ARRAY['Anne', 'Andrew', 'Margaret', 'Tymczak', 'Pfister', 'Ashcraft', 'Thompson', 'Smith', 'Schmidt', 'Knight', 'Wright', 'Xavier', 'Philip', 'Gnome', 'thought', 'laugh', 'Hugh', 'bough', 'McHugh', 'Michael', 'chemistry', 'chorus', 'church', 'Arch', 'orchestra', 'Bacher', 'Caesar', 'chianti', 'Czerny', 'focaccia', 'bellocchio', 'bacchus', 'accident', 'succeed', 'edge', 'Edgar', 'ghost', 'ghislane', 'cagney', 'tagliaro', 'biaggi', 'danger', 'ranger', 'Jose', 'San Jacinto', 'Jankelowicz', 'bajador', 'cabrillo', 'gallegos', 'dumb', 'thumb', 'campbell', 'Rogier', 'Hochmeier', 'island', 'sugar', 'Sholz', 'snider', 'schooner', 'schenker', 'resnais', 'artois', 'nation', 'match', 'Thomas', 'Arnow', 'Wasserman', 'Filipowicz', 'breaux', 'Zhao', 'quartz', 'science', 'school', 'whisper', 'what', 'write', 'psalm', 'pneumonia', 'aero', 'x-ray', '123', '', 'O''Brien', 'van Gogh', 'signal', 'sign', 'signed', 'vision', 'judge', 'lodge', 'bomber', 'climbing', 'queue', 'rhythm', 'yacht', 'Yvonne', 'huge', 'gauge', 'rough', 'daughter', 'through', 'enough', 'ambassador', 'mission', 'special', 'ocean', 'cheese', 'character', 'scholar', 'scissors', 'muscle', 'listen', 'often', 'castle', 'knack', 'comb', 'plumber', 'debt', 'receipt', 'aisle', 'autumn', 'column', 'Schwarz', 'why', 'wha', 'whr', 'wrh', 'a1b', 'a-b', 'b2b', 'x1c2']) AS t(w) ORDER BY w;
SELECT difference('Anne', 'Ann'), difference('Anne', 'Andrew'), difference('Anne', 'Margaret'), difference('', ''), difference('a', '');
SELECT levenshtein('GUMBO', 'GAMBOL'), levenshtein('GUMBO', 'GAMBOL', 2, 1, 1), levenshtein('extensive', 'exhaustive'), levenshtein('', 'abc'), levenshtein('abc', ''), levenshtein('é', 'e'), levenshtein('abc', 'ABC');
SELECT levenshtein_less_equal('extensive', 'exhaustive', 2), levenshtein_less_equal('extensive', 'exhaustive', 4), levenshtein_less_equal('extensive', 'exhaustive', 20), levenshtein_less_equal('extensive', 'exhaustive', -1), levenshtein_less_equal('a', 'abcdefgh', 0), levenshtein_less_equal('kitten', 'sitting', 1, 1, 1, 1), levenshtein_less_equal('same', 'same', 0);
SELECT levenshtein('ab', 'cd', 10, 1, 1), levenshtein('ab', 'cd', 1, 1, 10), levenshtein(repeat('a', 300), '');
SELECT levenshtein(repeat('a', 300), 'b');
SELECT metaphone('abc', 0);
SELECT metaphone('abc', 300);
SELECT metaphone(repeat('a', 300), 4);
SELECT metaphone('Thompson', 3), text_soundex('hello world!'), soundex(''), soundex('123abc');
CREATE TABLE xt_t (name text);
INSERT INTO xt_t VALUES ('Zoë'), ('zoe'), ('Ångström'), ('Smith'), ('Smyth');
SELECT name FROM xt_t WHERE unaccent(name) ILIKE 'zoe' ORDER BY name;
SELECT name FROM xt_t WHERE dmetaphone(name) = dmetaphone('smith') ORDER BY name;
SELECT proname, pg_get_function_result(oid) FROM pg_proc WHERE proname IN ('unaccent', 'levenshtein', 'metaphone', 'soundex') ORDER BY proname, pronargs;
CREATE INDEX xt_i ON xt_t (unaccent(name));
CREATE INDEX xt_i ON xt_t (soundex(name));
DROP EXTENSION fuzzystrmatch;
DROP EXTENSION unaccent;
DROP TABLE xt_t;
DROP EXTENSION fuzzystrmatch;
SELECT unaccent('é');
