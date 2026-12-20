CREATE SCHEMA warehouse;
CREATE TABLE public.goods (id integer PRIMARY KEY, code varchar(18) UNIQUE NOT NULL, label text DEFAULT 'widget', enabled boolean DEFAULT true);
CREATE INDEX goods_label ON public.goods (label);
COMMENT ON TABLE public.goods IS 'Product directory';
COMMENT ON COLUMN public.goods.label IS 'Display name';
CREATE TABLE warehouse.stock (sku integer PRIMARY KEY, quantity integer NOT NULL DEFAULT 0);
INSERT INTO public.goods VALUES (1,'A','one',true),(2,'B',NULL,false);
INSERT INTO warehouse.stock VALUES (1,12),(2,0);
