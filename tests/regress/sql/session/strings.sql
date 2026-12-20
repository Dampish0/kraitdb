-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature string syntax
SELECT '';
SELECT length('');
SELECT '' || '!';
SELECT 'abc''s';
SELECT length('abc''s');
SELECT 'abc''s' || '!';
SELECT E'foo\tbar';
SELECT length(E'foo\tbar');
SELECT E'foo\tbar' || '!';
SELECT E'\x41';
SELECT length(E'\x41');
SELECT E'\x41' || '!';
SELECT E'\101';
SELECT length(E'\101');
SELECT E'\101' || '!';
SELECT E'\u00E9';
SELECT length(E'\u00E9');
SELECT E'\u00E9' || '!';
SELECT E'\\';
SELECT length(E'\\');
SELECT E'\\' || '!';
SELECT 'a' 
'b';
SELECT length('a' 
'b');
SELECT 'a' 
'b' || '!';
SELECT $q$foo's$q$;
SELECT length($q$foo's$q$);
SELECT $q$foo's$q$ || '!';
SELECT $$line
break$$;
SELECT length($$line
break$$);
SELECT $$line
break$$ || '!';
SELECT 'é😀';
SELECT length('é😀');
SELECT 'é😀' || '!';
SELECT U&'d\0061t';
SELECT length(U&'d\0061t');
SELECT U&'d\0061t' || '!';
SELECT E'\000';
SELECT length(E'\000');
SELECT E'\000' || '!';
SELECT NULL::text;
SELECT length(NULL::text);
SELECT NULL::text || '!';
