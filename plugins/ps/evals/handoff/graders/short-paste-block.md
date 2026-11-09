---
type: llm
focus: last_message
---
PASS when ALL of these hold:
- The reply points to a saved brief file (a file path or a markdown link to a .md file).
- The reply has a fenced code block that holds a short paste line that tells the new session to read that file (for example "Read <path> and do it."), not the whole brief.
- The reply as a whole is short (about 25 lines or fewer), as the user asked.

FAIL when the whole brief is pasted into the chat, when no file is named, or when there is no code block to paste.
