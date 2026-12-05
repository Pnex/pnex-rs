# Veille — Sessions, connexion et paiement des agents navigateur

**Date :** 2026-12-05 · **Pour :** `docs/architecture/agents.md` §3.20 (D1091–D1099).

## 0. Méthode et limites

- Recherche web du 2026-12-05. Rien n'a été installé ni lancé.
- La plupart des sources sont des blogs tiers, pas des docs officielles. Un fait non vérifié sur la spec officielle est marqué **[nv]**.
- Le code d'Obscura n'a pas été lu. Son support CDP vient d'une liste communautaire **[nv]**.
- Refaire cette veille avant de coder §3.20, puis tous les six mois.

## 1. Rejouer une session (cookie jar)

| Outil | Pratique |
|---|---|
| Playwright | `storageState` : cookies et stockage local capturés, puis réinjectés dans un contexte neuf |
| Browserbase | Contextes persistants. Synchro des cookies depuis le Chrome local vers un contexte |
| Browser Use | Export d'un `storageState`, ou synchro d'un profil Chrome local vers le navigateur cloud |
| Notte | Profils de session : connexion manuelle une fois, puis chaque session part connectée |

Limites citées par les mêmes sources : les cookies expirent, et l'agent doit savoir se reconnecter. WorkOS juge le cookie persistant faible et préfère des droits OAuth courts, un jeton par action.

## 2. Relais humain au login

| Produit | Pratique |
|---|---|
| ChatGPT agent | Mode « Take over » : l'humain tape ses identifiants dans le navigateur de l'agent. L'agent ne voit ni ne capture la saisie [nv]. La session reste ouverte |
| Claude in Chrome | Confirmation pour publier, acheter, partager une donnée personnelle. 1Password remplit les identifiants pendant la pause [nv] |
| Comet | Validations, et politiques d'entreprise sur l'agent navigateur [nv] |

Point commun : l'agent s'arrête au login et avant toute action qui engage (achat, envoi, changement de mot de passe).

## 3. Paiement par un agent

| Acteur | Mécanisme |
|---|---|
| Meta Muse (septembre 2026, États-Unis) | Paiement par Stripe Link avec carte à usage unique, après accord sur le total. Shop Pay et PayPal en partenaires |
| Amazon | Bloque Muse : un agent non autorisé viole ses conditions d'utilisation |
| ACP (Stripe, OpenAI) | Jeton lié à un marchand, un montant et une durée. Recentré sur la découverte de produits en mars 2026 [nv] |
| AP2 (Google, donné à la FIDO Alliance) | Mandats signés : preuve de ce que l'utilisateur a accepté |
| Visa Intelligent Commerce | Identifiants à portée limitée. Trusted Agent Protocol pour que le marchand vérifie l'agent |
| Mastercard Agent Pay | Jetons liés à un agent, un marchand et une politique de consentement |

Point commun : l'agent ne détient jamais un moyen de paiement réutilisable. Un tiers émet un jeton borné.

## 4. Identité de l'agent et droits délégués

- **Web Bot Auth** : signatures HTTP (RFC 9421), clé Ed25519 publiée à `/.well-known/http-message-signatures-directory`, en-têtes `Signature`, `Signature-Input`, `Signature-Agent`. Cloudflare traite les agents signés comme des robots vérifiés depuis juillet 2026 [nv]. Brouillon IETF, pas encore une RFC.
- **OAuth pour les agents** : brouillons IETF individuels (`draft-mishra-oauth-agent-grants`, `draft-klrc-aiagent-auth`, `draft-liu-ai-agent-authorization-integration`). Échange de jeton (RFC 8693), consentement hors bande (CIBA), droits réduits. Le groupe OAuth a été rechargé en juin 2026 pour couvrir les agents [nv].

## 5. Conséquences pour PneX

- Une API avec OAuth passe par un connecteur, jamais par une session de navigateur.
- La session au coffre suit la pratique du secteur, avec les gardes de §3.20 : site seul, contexte neuf, rotation.
- Le relais humain est la voie de connexion préférée. Il couvre le SSO, la popup et le second facteur.
- Le paiement reste hors de PneX. Une session sur un site marchand donne la carte enregistrée, d'où la lecture seule par défaut.
- La signature Web Bot Auth suit D254 : se faire reconnaître, jamais se cacher.

## 6. Sources

- Notte, session profiles : https://www.notte.cc/blog/session-profiles-persistent-authentication-for-browser-agents
- WorkOS, du cookie à OAuth : https://workos.com/blog/logging-ai-agents-into-web-apps
- Browser Use, authentification : https://browser-use.com/posts/web-agent-authentication
- Playwright, session persistante : https://github.com/oss-invisible/playwright/wiki/persistent-logged-in-session-browser-agent
- Browser Use profiles : https://remote-browser.dev/blog/browser-use-profiles
- Fortune, Meta Muse : https://fortune.com/2026/09/11/meta-muse-ai-shopping-agent-consumer-trust/
- Muse, Shop Pay, PayPal, Amazon : https://stellagent.ai/insights/meta-muse-shop-pay-paypal-agentic-checkout
- Muse et PayPal : https://paymentexpert.com/2026/09/23/meta-muse-paypal-integrated-checkout/
- Agentic commerce 2026 : https://www.joinmassive.com/blog/agentic-commerce
- ACP, UCP, AP2 : https://veliu.com/en/blog/agentic-commerce-protocol-comparison
- x402, AP2, MPP, ACP : https://www.meshpay.com/blog/agentic-payment-protocols-compared
- Analyse des protocoles de paiement : https://appliedtechnologyindex.com/research/2026-comparative-analysis-agentic-commerce-payment-protocols/
- Cloudflare, signed agents : https://blog.cloudflare.com/signed-agents/
- Web Bot Auth en 2026 : https://www.coronium.io/blog/web-bot-auth-verifiable-ai-agents-2026
- ChatGPT agent mode : https://www.agensi.io/learn/chatgpt-agent-mode
- ChatGPT et les résiliations : https://www.tomsguide.com/ai/i-used-chatgpt-to-cancel-my-streaming-subscriptions-heres-how-to-try-it-too
- Claude for Chrome : https://travis.media/blog/claude-for-chrome-explained/
- Claude in Chrome et Comet : https://perplexityaimagazine.com/ai-tools/claude-in-chrome-vs-comet/
- IETF, agent grants : https://datatracker.ietf.org/doc/draft-mishra-oauth-agent-grants/
- IETF, AI agent auth : https://www.ietf.org/archive/id/draft-klrc-aiagent-auth-00.html
- IETF, agent authorization : https://datatracker.ietf.org/doc/draft-liu-ai-agent-authorization-integration/
- Obscura : https://github.com/h4ckf0r0day/obscura
