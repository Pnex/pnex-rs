---
id: kits
title: Kits of the hub
kind: feature
pages: /kits, /admin/status
nodes:
err_codes: kit-hub-off, kit-hub-unreachable, kit-none, kit-changed, kit-pnex, kit-pack, kit-bind, kit-signature, kit-tap-none, kit-tap-taken, kit-folder-invalid
tools:
tags: kit, kits, share as a kit, partager en kit, export, describe your task, décrivez votre tâche, hub, hub of kits, hub des kits, install a kit, installer un kit, slot, param, catalogue, catalog, sovereign, souverain, air-gap, internal repository, dépôt interne, git, tap, taps, signed, signé, signature, cosign, public key, clé publique
---
A kit is a folder of YAML manifests that another organization can install: flows, rules, channels, dashboards and the like, with the objects it needs from you named as slots. The hub of kits is a Git repository. **Knowledge › Kits** lists the kits of the hub and the kits this organization installed.

## Install a kit
1. Open **Knowledge › Kits** and click a kit. The page shows its README, the objects it writes and what it needs: packs, secrets, connectors. Click an object to read its whole YAML manifest before you install.
2. Under **Install**, choose an object of this organization for each slot, and change a param if its default does not fit. A param marked **Required: no default value** must be filled before you can install.
3. Click **Install the kit**. The objects are written with your rights: you need the Member role, and each object needs the permission it always needs.

The install is kept under **Installed in this organization**, with the version, the commit of the hub, who installed it and the objects written. An agent, a flow or an access key cannot install a kit: only a person can.

## Update an installed kit
Open the kit again in **Knowledge › Kits**. When the organization already holds an install of it, the page shows **Update from version …**: each object of the kit with **To create**, **To update**, **Unchanged** or **No longer in the kit, kept**. The form starts from the slots and params of the install.
- **Changed in the organization since the install**: someone edited this object after the install. The update writes over that change: read the lines before you go on.
- An object that the new version no longer has stays in the organization. An update deletes nothing.
- A slot that the new version adds has no binding yet: choose an object for it, then the changes show.
Click **Update the kit**. The update is kept as a new install.

## Read kits from another tap (admin)
A tap is a Git repository of kits that this organization reads next to the hub. On **Knowledge › Kits**, section **Taps**, an admin clicks **Add a tap** and gives:
- a name (lowercase letters, digits and dashes; `hub` is the hub of the platform);
- the HTTPS address of the repository;
- for a private repository, a token, kept in the vault of the organization and never shown again;
- the public key its kits are signed with, if any.
At most 10 taps. With two taps or more, the **Tap** list above the catalogue chooses where the kits are read. **Turn off** on the `hub` row stops this organization from reading the hub; a hub turned off for the platform stays off. Removing a tap keeps the kits already installed from it.

## Share objects as a kit
On **Knowledge › Kits**, click **Share as a kit**. Give the name of the kit, then add each object by its kind and its name, as this organization shows it. Click **Download the kit**: PNeX reads these objects with your rights and gives the folder of the kit as a ZIP. A secret is named, never given, and an object the kit does not hold becomes a slot. You need the Member role; an agent or an access key cannot share.
The ZIP holds a `README.md`. When a value of an object may belong to this organization (a field ending in `_id`, such as a device), its section **Before you share** lists it: make each one a param of the kit before you share it.
Then, outside PNeX: unzip it into `kits/<name>` of a clone of the tap, run `pnex kit check`, commit with `git commit -s`, push and open a merge request. PNeX does none of these Git steps.

## Signed kits
Each kit of the list shows **Signed** when its files carry a valid signature of the key of its tap. The page of the kit says **Signed**, **Not signed** or **Wrong signature**.
- **Not signed**: nothing tells who wrote the files. Read the objects it writes before you install it.
- **Wrong signature** (`kit-signature`): the files changed after the signature, or the tap holds another key. The kit cannot be installed. Tell the people who keep the tap.

## Choose the hub, or none (platform admin)
**System › Platform status**, card **Hub of kits**:
- **Use the public hub** fills the address of the public repository.
- An internal repository: give its HTTPS address and, for a private one, an access token. The token stays in the platform vault and is never shown again.
- **Public key**: the PEM key the kits of the hub are signed with (cosign). Empty: no kit shows as signed.
- **Turn the hub off**: the Kits page shows no catalogue and PNeX never reaches the hub. Everything else works as usual. The installs already made stay listed.

Without a setting, the deployment gives the hub (`PNEX_HUB_URL`; empty turns it off).

## Good to know
- **The hub is off** (`kit-hub-off`): a platform admin turned it off, or the deployment did. Ask them to set a hub on the Platform status page.
- **The hub does not answer** (`kit-hub-unreachable`): the repository is down, the address is wrong, the token is refused, or the network of the server does not reach it. PNeX waits 10 seconds at most, then the rest of the app goes on. Try again later, or ask a platform admin to check the address and the token.
- **The hub changed** (`kit-changed`): someone pushed to the hub since you opened the kit. Open it again, then install.
- **This kit installs on PNeX … only** (`kit-pnex`): the kit asks for another version of PNeX than this server.
- **Install the pack … first** (`kit-pack`): open **Knowledge › Ontology › Packs** and install the pack at the version shown.
- **The kit does not install with these choices** (`kit-bind`): a slot is empty, a param has the wrong form, or an object of the kit is refused. The message says which.
- **No such kit** (`kit-none`): the kit left the hub. Refresh the page.
- **No such tap** (`kit-tap-none`): the tap was removed. Choose another one in the **Tap** list.
- **This name is taken** (`kit-tap-taken`): the organization already has a tap of this name. Choose another name.
- **These files are no valid kit** (`kit-folder-invalid`): a kit installed from a folder with the command line has no `kit.yaml`, or a file of it is refused. The message says which.
- A kit installed from a folder by a person with the command line is listed under **Installed in this organization** too. Its next install from the folder keeps its slots and params, and shows the objects the organization changed since.
- A missing secret does not stop the install, but the object that uses it fails until you add it on the **Secrets** page.
