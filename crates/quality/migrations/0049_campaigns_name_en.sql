-- A campaign's name in English (decision 0098): shown instead of its name
-- to whoever reads in English; the advisors' e-mails and the dashboards'
-- filter keep its name. Only added.
ALTER TABLE quality.campaigns ADD COLUMN name_en text;
