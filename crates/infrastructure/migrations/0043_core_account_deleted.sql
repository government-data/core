-- `core.account.deleted` (decision 0107): the core publishes one event of
-- its own topic at version 1 for every account deleted, in the same
-- transaction, as `core.iam.changed` is (0033). A module that keeps
-- something of a person (quality's advisor links and offices) removes it.
-- `data` names the account by its id only, never its e-mail:
-- `{"account": "<uuid>"}`. The notice wakes the reads that wait.
-- An expansion: a function and a row trigger.
CREATE FUNCTION public.publish_core_account_deleted() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    INSERT INTO public.module_events (id, topic, version, publisher, occurred_at, data)
    VALUES (gen_random_uuid(), 'core.account.deleted', 1, 'core', now(),
            jsonb_build_object('account', OLD.id::text));
    PERFORM pg_notify('module_events', 'core.account.deleted');
    RETURN NULL;
END;
$$;

CREATE TRIGGER publish_core_account_deleted
    AFTER DELETE ON public.admin_users
    FOR EACH ROW EXECUTE FUNCTION public.publish_core_account_deleted();
