# Nomi Tools

A command-line tool for synchronizing conversations from Nomi.ai to an encrypted PostgreSQL database.

## Sync Command

Synchronize messages from Nomi.ai to your local encrypted database:

```bash
# To sync all conversations
nomi-tools sync

# To view conversations
nomi-tools view
```

### Features

- **Encrypted Storage**: Messages stored with AES-256-GCM encryption
- **Incremental Sync**: Only fetches new messages since last sync
