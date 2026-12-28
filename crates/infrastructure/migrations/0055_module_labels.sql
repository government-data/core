-- A module's words for its permissions' texts as the installation names
-- them (quality decision 0112, ruling 7): an object by module name, each
-- `{en: {word: text}, es: {word: text}}`, put over the defaults its
-- manifest declares wherever the core shows those texts.
ALTER TABLE public.orq_updater ADD COLUMN module_labels jsonb;
