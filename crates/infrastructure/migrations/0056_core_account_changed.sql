-- `core.account.changed` (quality decision 0112): the core publishes one
-- event of its own topic at version 1 for every account created (an
-- invitation included) and for every account whose e-mail changes, in the
-- same transaction, as `core.account.deleted` is (0043). A module that
-- links people by their e-mail (quality's owner links) links that account
-- at once, instead of at its directory's next cut. `data` names the
-- account by its id only, never its e-mail: `{"account": "<uuid>"}`. The
-- notice wakes the reads that wait.
-- An expansion: a function and two row triggers.
CREATE FUNCTION public.publish_core_account_changed() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    INSERT INTO public.module_events (id, topic, version, publisher, occurred_at, data)
    VALUES (gen_random_uuid(), 'core.account.changed', 1, 'core', now(),
            jsonb_build_object('account', NEW.id::text));
    PERFORM pg_notify('module_events', 'core.account.changed');
    RETURN NULL;
END;
$$;

CREATE TRIGGER publish_core_account_created
    AFTER INSERT ON public.admin_users
    FOR EACH ROW EXECUTE FUNCTION public.publish_core_account_changed();

CREATE TRIGGER publish_core_account_email_changed
    AFTER UPDATE OF email ON public.admin_users
    FOR EACH ROW WHEN (OLD.email IS DISTINCT FROM NEW.email)
    EXECUTE FUNCTION public.publish_core_account_changed();
