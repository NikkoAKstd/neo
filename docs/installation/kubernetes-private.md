# Private network, with only Teams public

For a company that runs neo on Azure, AWS or Google Cloud and wants the interface, the database and the models on its private network. Microsoft Teams still calls neo from the Internet, and no private link covers that call: the Helm chart can publish that single address on a second Ingress.

> **What was tried.** The chart's rendering is tested (`scripts/test-helm-chart.sh`): the public Ingress carries only the paths below. It has **not** been tried on a real Azure, AWS or Google Cloud network, nor with a real Teams tenant. The recipes below come from the providers' documentation.

Start from [Kubernetes and SSO](kubernetes-sso.md); this page only adds what a private network changes.

## Every flow

| Flow | Path |
|---|---|
| People → interface, terminal | private: VPN, ExpressRoute / Direct Connect / Interconnect, internal load balancer |
| Teams → neo | **public**, one path (`/api/chat/teams`), behind a WAF or gateway |
| Programs → [inbound webhooks](../webhooks.md) | public only if they are outside the network (`publicIngress.hooks`) |
| neo → Teams and Entra ID | outbound, through a firewall with a list of hosts (below) |
| neo → models, PostgreSQL, vault, container registry | private endpoint (Private Endpoint, PrivateLink, Private Service Connect) with private DNS |

Outbound hosts for Teams: `login.microsoftonline.com`, `login.botframework.com`, `smba.trafficmanager.net`, and `*.sharepoint.com` for files. Your identity provider's issuer must be reachable too.

## The two Ingresses

Install an internal ingress controller for the interface and keep a public one for the bot (two `IngressClass`es, for instance `nginx-internal` and `nginx`):

```yaml
variant: ingress
ingress:
  host: neo.corp.example.com        # private DNS
  className: nginx-internal
publicIngress:
  enabled: true
  host: bot.example.com             # public DNS, its own certificate
  className: nginx
  # hooks: true                     # only if callers of inbound webhooks are outside
```

- The public name carries `POST /api/chat/teams` (and `/api/hooks/` with `hooks: true`), nothing else: `/`, `/oauth2/` and `/api/ws` answer 404 there.
- The chart adds those paths to `OAUTH2_PROXY_SKIP_AUTH_ROUTES`: they prove their right to neo, which checks the signature of every call and records refusals in the audit log. Routes you already opened stay.
- The two names must differ, or the chart refuses to render.

**In neo** (Settings → Integrations → Slack and Teams → Teams), the public address is the private one, `https://neo.corp.example.com`: it is used for the links that neo writes in messages. **In Azure**, set the bot's *messaging endpoint* to `https://bot.example.com/api/chat/teams`, not the address the screen shows.

## Filtering and flooding

The chart's default annotations limit requests per source address (`limit-rps`). Put a WAF or a gateway in front of the public name if your company requires one. Restricting it to Microsoft's address ranges is **not** officially supported by Microsoft for bots, and pages disagree: if you try it, treat it as an extra barrier, never as proof of who calls. neo verifies the token of every call in any case.

## A recipe on Azure

1. **Network**: one VNet with a subnet for AKS and one for private endpoints; people reach it by VPN or ExpressRoute.
2. **AKS**: private cluster if the API server must not be public. Two ingress controllers: one with `service.beta.kubernetes.io/azure-load-balancer-internal: "true"`, one public.
3. **Azure OpenAI**: a private endpoint and the private DNS zone `privatelink.openai.azure.com`; disable public network access. Declare it as an [OpenAI-compatible provider](../config/models.md).
4. **Azure Database for PostgreSQL**: a private endpoint (or VNet integration); see [high availability](../high-availability.md).
5. **Registry and secrets**: Container Registry and Key Vault with private endpoints.
6. **Outbound**: Azure Firewall with the hosts above.
7. **Public name**: Application Gateway with WAF in front of the public controller if wanted. Application Gateway does not validate Microsoft's token; API Management can, neo does it either way.

| Need | AWS | Google Cloud |
|---|---|---|
| Cluster | EKS | GKE |
| Internal load balancer | `service.beta.kubernetes.io/aws-load-balancer-scheme: internal` | `networking.gke.io/load-balancer-type: "Internal"` |
| Models | Bedrock, through PrivateLink | Vertex AI, through Private Service Connect |
| PostgreSQL | RDS in private subnets | Cloud SQL with a private IP |
| Outbound filtering | Network Firewall | Cloud NGFW |
| WAF | AWS WAF | Cloud Armor |

## Without any inbound opening: Slack

Slack needs no public address: neo connects to Slack ([Socket Mode](../chat.md)). A deployment that only uses Slack leaves `publicIngress` off and only needs outbound access to Slack.
