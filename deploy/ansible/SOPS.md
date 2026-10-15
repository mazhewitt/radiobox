# SOPS Workflow

Radiobox keeps deployment secrets in encrypted inventory files under `deploy/ansible/inventory/`.
The control machine decrypts them locally with `sops`; the age private key never leaves the laptop.

## One-time setup

Install the local tooling:

```sh
brew install sops age
ansible-galaxy collection install -r deploy/ansible/requirements.yml
```

Generate the operator keypair at the default SOPS location:

```sh
mkdir -p ~/.config/sops/age
age-keygen -o ~/.config/sops/age/keys.txt
```

`.sops.yaml` in the repo already contains the current public recipient.

## Editing secrets

Edit the tracked encrypted group vars file in place:

```sh
sops deploy/ansible/inventory/group_vars/laptop_vms.sops.yml
```

Or migrate values out of a legacy resolver env file:

```sh
python3 deploy/ansible/migrate_legacy_env.py --env-file resolver/.env
```

Use `host_vars/*.sops.yml` only when a secret genuinely belongs to one host.

## Backing up the key

Keep the primary key only at `~/.config/sops/age/keys.txt`.
Create at least one encrypted backup and store it outside git.

### To the Aduki NAS (recommended)

`deploy/scripts/sops-key-nas.sh` backs the key up to, and restores it from, the
Aduki NAS over SSH. It passphrase-encrypts with `age -p` before upload (the
plaintext key never leaves the laptop) and sha256-verifies the uploaded copy.

```sh
deploy/scripts/sops-key-nas.sh backup     # encrypt -> upload to NAS
deploy/scripts/sops-key-nas.sh restore     # download -> decrypt locally
```

Credentials are read from the repo `.env` (`ADUKI_NAS_USERNAME`,
`ADUKI_NAS_PASSWORD`); no need to `source .env` first. By default the encrypted
blob lands at `aduki-nas:/volume3/ImportantFiles/radiobox-backups/radiobox-sops-age-key.txt.age`.
`restore` writes the decrypted key to `keys.txt.restored` so it won't clobber a
live key — review it, then `mv` it into place. Override paths via
`NAS_REMOTE_DIR`, `NAS_BACKUP_NAME`, `AGE_KEY_FILE`, `RESTORE_OUT`, `ADUKI_NAS_HOST`.

The NAS is a Synology with the SFTP subsystem disabled and no home directory for
the service account, so the script streams over an `ssh … cat` exec channel to an
absolute path on a shared folder rather than using sftp/scp.

Store the age passphrase in your password manager — it is separate from the NAS
password, and the NAS copy is useless without it.

### Manual (removable media or any other location)

```sh
age -p -o ~/Downloads/radiobox-sops-age-key.txt.age ~/.config/sops/age/keys.txt
```

That command prompts for a passphrase and writes a passphrase-encrypted backup file.
Store the passphrase in your password manager, then move the encrypted backup to your backup location.

Restore with:

```sh
age -d -o ~/.config/sops/age/keys.txt.restored ~/Downloads/radiobox-sops-age-key.txt.age
chmod 600 ~/.config/sops/age/keys.txt.restored
```

## Validation

Check that Ansible can read encrypted inventory from the repo root:

```sh
cd deploy/ansible
ansible-inventory --host radiobox-vm
```