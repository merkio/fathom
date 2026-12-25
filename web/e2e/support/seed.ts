// What every run starts with. Nothing changes `shop`; tests that write make tables of their own
// in `scratch`, so that repeated and parallel runs see the same data.

export const BIG = "9223372036854775807";
export const DECIMAL = "12345678901234567890.1234567890";

export const postgresSeed = (limited: string) => `
CREATE DATABASE shop;
CREATE DATABASE empty_db;
CREATE DATABASE hidden;
CREATE DATABASE wide;
CREATE DATABASE scratch;
CREATE ROLE limited LOGIN PASSWORD '${limited}';
REVOKE CONNECT ON DATABASE hidden, wide, scratch, postgres, template1 FROM PUBLIC;
GRANT CONNECT ON DATABASE shop, empty_db TO limited;
`;

export const postgresShopSeed = () => `
CREATE TABLE customers (id bigint PRIMARY KEY, name text NOT NULL, plan text, note text);
INSERT INTO customers VALUES (1, 'Olivia', 'Free', ''), (2, 'Liam', NULL, 'x'), (3, 'Emma', 'Pro', NULL);
CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint NOT NULL REFERENCES customers (id),
  total numeric(12,2) NOT NULL, created_at timestamptz NOT NULL DEFAULT now());
INSERT INTO orders (id, customer_id, total) VALUES (10, 1, 9.50), (11, 2, 20.00);
CREATE TABLE order_items (id bigint PRIMARY KEY, order_id bigint NOT NULL REFERENCES orders (id), sku text);
CREATE VIEW paying_customers AS SELECT id, name FROM customers WHERE plan = 'Pro';
CREATE TABLE extremes (id bigint PRIMARY KEY, big bigint, exact numeric, blob bytea, empty text, nothing text,
  long text);
INSERT INTO extremes VALUES (1, ${BIG}, ${DECIMAL}, '\\x00ff10414243', '', NULL, repeat('long value ', 400));
CREATE SCHEMA sales;
CREATE TABLE sales.leads (id int PRIMARY KEY);
GRANT USAGE ON SCHEMA public, sales TO limited;
GRANT SELECT ON ALL TABLES IN SCHEMA public, sales TO limited;
`;

export const postgresWideSeed = () => `
DO $$
BEGIN
  FOR i IN 1..3000 LOOP
    EXECUTE format('CREATE TABLE t_%s (id int)', lpad(i::text, 4, '0'));
    IF i % 200 = 0 THEN COMMIT; END IF;
  END LOOP;
END $$;
`;

export const mysqlSeed = (limited: string) => `
CREATE DATABASE shop;
CREATE DATABASE empty_db;
CREATE DATABASE hidden;
CREATE USER limited@'%' IDENTIFIED BY '${limited}';
GRANT SELECT ON shop.* TO limited@'%';
GRANT SELECT ON empty_db.* TO limited@'%';
CREATE TABLE shop.customers (id bigint PRIMARY KEY, name text NOT NULL, plan text);
INSERT INTO shop.customers VALUES (1, 'Olivia', 'Free'), (2, 'Liam', NULL);
CREATE TABLE hidden.secrets (id int PRIMARY KEY);
`;

export const clickhouseSeed = (limited: string) => `
CREATE DATABASE shop;
CREATE DATABASE empty_db;
CREATE DATABASE hidden;
CREATE TABLE shop.events (id UInt64, name String) ENGINE = MergeTree ORDER BY id;
INSERT INTO shop.events VALUES (18446744073709551615, 'last');
CREATE TABLE hidden.secrets (id Int32) ENGINE = MergeTree ORDER BY id;
CREATE USER limited IDENTIFIED BY '${limited}';
GRANT SELECT ON shop.* TO limited;
GRANT SHOW ON empty_db.* TO limited;
`;
