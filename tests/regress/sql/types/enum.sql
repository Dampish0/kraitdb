-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature enums
CREATE TYPE rg_mood AS ENUM ('sad','ok','happy');
SELECT 'sad'::rg_mood = 'sad';
SELECT 'sad'::rg_mood < 'sad';
SELECT 'sad'::rg_mood > 'sad';
SELECT 'sad'::rg_mood = 'ok';
SELECT 'sad'::rg_mood < 'ok';
SELECT 'sad'::rg_mood > 'ok';
SELECT 'sad'::rg_mood = 'happy';
SELECT 'sad'::rg_mood < 'happy';
SELECT 'sad'::rg_mood > 'happy';
SELECT 'ok'::rg_mood = 'sad';
SELECT 'ok'::rg_mood < 'sad';
SELECT 'ok'::rg_mood > 'sad';
SELECT 'ok'::rg_mood = 'ok';
SELECT 'ok'::rg_mood < 'ok';
SELECT 'ok'::rg_mood > 'ok';
SELECT 'ok'::rg_mood = 'happy';
SELECT 'ok'::rg_mood < 'happy';
SELECT 'ok'::rg_mood > 'happy';
SELECT 'happy'::rg_mood = 'sad';
SELECT 'happy'::rg_mood < 'sad';
SELECT 'happy'::rg_mood > 'sad';
SELECT 'happy'::rg_mood = 'ok';
SELECT 'happy'::rg_mood < 'ok';
SELECT 'happy'::rg_mood > 'ok';
SELECT 'happy'::rg_mood = 'happy';
SELECT 'happy'::rg_mood < 'happy';
SELECT 'happy'::rg_mood > 'happy';
SELECT 'bad'::rg_mood::text;
SELECT enum_first(NULL::rg_mood)::text;
SELECT enum_last(NULL::rg_mood)::text;
SELECT enum_range(NULL::rg_mood)::text;
ALTER TYPE rg_mood ADD VALUE 'fine' AFTER 'ok';
ALTER TYPE rg_mood RENAME VALUE 'fine' TO 'good';
SELECT enum_range(NULL::rg_mood)::text;
DROP TYPE rg_mood;
