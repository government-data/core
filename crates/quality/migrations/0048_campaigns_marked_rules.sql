-- Decision 0105: a campaign follows its datasets' rules not marked
-- `campaign: false`, of some dimensions or of all. The scopes by rule id and
-- by field go: those campaigns follow every dimension; one by dimensions
-- keeps them.
UPDATE quality.campaigns
SET rules = jsonb_build_object(
    'kind', 'marked',
    'dimensions', CASE WHEN rules->>'kind' = 'dimensions' THEN rules->'dimensions' ELSE '[]'::jsonb END
)
WHERE rules->>'kind' <> 'marked';
