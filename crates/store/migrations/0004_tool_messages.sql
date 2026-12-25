-- Id of the tool call a `tool` message answers (`tool_calls_json` already
-- exists on assistant messages).
ALTER TABLE messages ADD COLUMN tool_call_id TEXT;
