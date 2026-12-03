---
id: profile
title: Profile
kind: feature
pages: /profile
nodes: 
err_codes: 
tools: 
tags: profile, account, connections, relations, linkedin, share, partage, language, langue, timezone, date format, theme, notices, avis, e-mail, password, mot de passe, logout, sign out, version, certificate
---
The Profile page holds your personal account settings: identity (read-only), preferences such as interface language, timezone and date format, password change, sign-out, and the app and server versions.

## What you can do
- **Profile information**: shows your **Username** and **Email**. These fields are managed by the authentication server (Rauthy) and cannot be edited here.
- **Preferences**: choose the **Language** (English or Français; applied immediately), the **Timezone**, the **Date format** and the **Theme** (Light, Dark, Auto), then click **Save Changes**.
- **Account** → **Change password**: redirects to the authentication server's password reset flow.
- **Account** → **Log out**: ends your session.
- **Connections sharing** → **Share my LinkedIn connections with <organization>**: off by default, your connections stay in your personal organization. On, the connections your own flow "Prospecting · my LinkedIn connections" reads also land in the current organization, linked by "knows" from the person that stands for you (found by your email, else created). Off, those links close with their history kept, and each person nobody else knows and nobody edited becomes an erasure proposal in Proposals. You need the right to write objects in that organization; switch organization to share with another one.
- **About**: shows the application version, the API contract and the server version — useful when reporting a problem.
- **Server root certificate**: download pnex-ca.crt (or scan its QR code from a phone) and install it so phones and computers trust this server's HTTPS connection; the SHA-256 fingerprint lets you check it.

## Good to know
- The theme (Light, Dark or Auto) is stored in your profile and applied to the whole interface.
- **Also e-mail me my notices** (on by default): a notice addressed to you, such as a proposal awaiting your decision, also goes to your account e-mail, in the language chosen here. Untick it to keep only the bell; the bell always stays.
- Preferences are personal: they do not change anything for other members of your organizations.
- Organization settings (members, roles, LLM providers) are not here: they live in Organizations.
