# Pony's interface

What the desktop app shows, in TypeScript and React. It has no agent logic: it draws the events of
Pony's background process and sends commands to it.

```
npm install
npm run dev        # http://127.0.0.1:5199 with made-up sessions
npm test
npm run build
npm run protocol   # writes src/protocol.gen.ts from crates/pony-protocol
```

| Path | |
|---|---|
| `src/api.ts` | everything that the interface can ask for |
| `src/backend` | how it asks: the desktop app, a WebSocket, or made-up sessions |
| `src/session.ts` | turns the events of a session into what the chat shows |
| `src/store.ts` | the state, and what the user can do |
| `src/ui` | the components |

The window can be as narrow as a phone. The session list is a drawer then, and the panels take the
whole width.
