-- The role an outpost reads with (it-operations.md D1020). Run it on the primary: it
-- reaches the replicas by itself. Its rights are the real guard against a write.
-- Set the password with \password pnex_reader, never in this file.
CREATE ROLE pnex_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS
  CONNECTION LIMIT 2;
ALTER ROLE pnex_reader SET default_transaction_read_only = on;
ALTER ROLE pnex_reader SET statement_timeout = '60s';

GRANT USAGE ON SCHEMA public TO pnex_reader;
-- Name the columns, never the whole table: a password column added later stays closed.
GRANT SELECT (id, site_id, start_date, end_date, is_active) ON public.licenses TO pnex_reader;
