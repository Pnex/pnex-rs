---
id: access
title: Access (roles, teams, assignments, service accounts, directory)
kind: feature
pages: /access
nodes: 
err_codes: directory-group-not-found, app-not-found, app-version-conflict, access-denied, iam-escalation, iam-role-key-taken, iam-role-not-found, iam-team-name-taken, iam-team-not-found, iam-assignment-duplicate, iam-assignment-not-found, iam-member-not-found, iam-own-attributes, iam-version-conflict, iam-service-account-not-found, iam-service-account-name-taken, iam-access-key-not-found, iam-access-key-limit, access-key-not-allowed, as-of-required, as-of-unsupported
tools: 
tags: access, directory, annuaire, SCIM, provisioning, Entra ID, Okta, authentik, visibility rule, visible objects, attribute, row rights, objets visibles, règle de visibilité, application, app, scope, change feed, role, custom role, permission, team, assignment, service account, access key, api key, external application, accès, rôle, équipe, attribution, compte de service, clé d'accès, point-in-time, backtest, as_of
---
The Access page (Settings › Access) decides who can do what in the selected organization. Only Owners and Admins see it and change it; the assistant never changes access.

## Roles
- Every action needs a **permission** `service:verb` (`flows:read`, `flows:deploy`, `dashboards:write`…).
- The four **managed roles** — Viewer, Member, Admin, Owner — are the membership roles of the Organizations page. They cannot be edited; open one with **View** to see its permissions.
- A **custom role** is a list of permissions. In its grid, one click on a permission allows it, a second click denies it, a third clears it. A denial wins over every other role the person holds (useful for "everything except…"). A custom role never includes access management itself.
- You can only create or give a role whose permissions you hold yourself (*iam-escalation* otherwise).

## Teams and assignments
- A **team** groups members to give them a role at once; manage its members with **Members**.
- A team's **Shared channel of notices** (Slack, Teams, any channel of Notifications): a notice addressed to the team, such as a proposal to decide, also goes there, besides each member's personal notice.
- An **assignment** gives a role to a member, a team or a service account, on top of the membership role, over the whole organization (**Give a role**). **Take back** removes it. Changes apply on the person's next action, no new sign-in needed.
- A member who leaves the organization loses their teams and assignments there.
- A member can carry **attributes** (a key and its values, such as a region). An Owner or an Admin sets them, never for themselves (*iam-own-attributes*: ask another Owner or Admin). *iam-member-not-found*: the person left the organization. Visibility rules compare them with the objects.

## Directory
- **Access › Directory** connects the company directory (Entra ID, Okta, Keycloak, authentik) with SCIM. Copy the **Address** and the token from **Issue the token** into the provisioning settings of the directory. The token is shown once; **Replace the token** stops the directory until the new one is entered there, **Revoke the token** stops it for good.
- A person the directory adds waits in **To validate** (*Member from the directory*): an Owner or an Admin accepts. With **Add people without a decision**, they are accepted at once.
- An accepted person joins as a Viewer at their next sign-in with that email, once the identity provider verified it. Give another role on the Organizations page or with an assignment.
- A person the directory deactivates or deletes leaves the organization at their next action, with their assistant conversations; what they wrote stays. An Owner is never removed by the directory: the directory reports a refusal, and an Owner removes them on the Organizations page.
- **Groups**: the directory sends its groups. A group gives no role until an Owner or an Admin chooses one in **Role it gives** (Viewer, Member or Admin, never Owner). Once one group gives a role, the directory decides the role of its people: the highest of their groups, Viewer without one, so a role given on the Organizations page is replaced. An Owner keeps their role.

## Visible objects
- A **visibility rule** (**Access › Visible objects**, one per object type) compares a property of the object with an attribute of the member. The member sees only the objects where the two are equal: in lists, counts, search, graphs, links and exports. A write that would put an object out of their own sight is refused on that property.
- The property is a list of values or a reference, never a free text. A system type (device, flow, site…) has no rule.
- The rule applies as soon as it is saved. A member without the attribute sees no object of the type, so fill in **Attributes of the members** on the same tab. A service account has no attributes and sees none of them either.
- Owners and Admins see every object. To hide an object from them too, use a marking.
- **Good to know** gives the number of objects without a value (only Owners and Admins see them) and the Tables that hold the same data: a rule does not protect a Table, a marking does.
- **View as** on a member gives, for each type under a rule, how many objects they see out of how many, and a few they do not see. Nobody acts as the member.
- "I no longer see an object" or "a link opens on not found": the member's attributes do not hold the value of the object. An Owner or an Admin checks them on this tab.

## Service accounts and access keys
- A **service account** lets an external application (a website server, a script on a server) read data of the organization. It holds nothing until it is given a role, and it only ever reads: it never writes, never manages access, never uses the assistant.
- Open **Access keys** to create a key (expiry within a year, two active keys at most for a replacement without a cut). The key is shown **once**: copy it then, keep it on the application's server, never in a browser page.
- Tick **Point-in-time key** for a key used to train or backtest a model: every read must give its date (`as_of`), otherwise it is refused with `as-of-required`; reads that cannot answer as of a date, and every write, are refused with `as-of-unsupported`. Catalogues (object types, packs, datasets) stay readable. Use a normal key for the live program.
- **Revoke** stops a key at once; deleting the service account stops all its keys.

## Applications
- An **application** is an external program built on the organization's data (a site, a business tool). Declare it under **Applications** with a key, the **service account** it signs in with (one application per account) and its **scope**: the object types, link types and media kinds it reads, and the largest media it copies.
- Its **object sets** are queries it runs by name (one type of its scope each, links followed only inside the scope); a value "$code" is a parameter it gives when it runs the set.
- The application follows the organization's changes through the change feed and only receives what its scope holds, even if its role would let it read more.
- Deleting an application keeps its service account and keys: delete them under **Service accounts** to cut it off.
