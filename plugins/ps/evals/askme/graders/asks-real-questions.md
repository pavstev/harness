---
type: llm
focus: trace
---
PASS when the agent asked the user design questions before any build, either with the AskUserQuestion tool or in plain text, and ALL of these hold:
- At least 2 questions are about real, costly decisions for magic-link login (for example token lifetime or single use, how tokens are stored (hashed or not), rate limits or abuse, session handling after login, what happens with an unknown email, email delivery).
- Each question offers 2 to 4 concrete options (not only an open question).
- No implementation code was written (no route handlers, SQL schema files or similar).

FAIL when the agent jumped into code, asked only vague or generic questions, or asked nothing.
