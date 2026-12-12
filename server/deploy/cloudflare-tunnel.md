# Cloudflare Tunnel deployment (chosen path)

Cloudflare Tunnel provides an HTTPS endpoint over an outbound connection. The service can keep listening on loopback.

## Model

```text
Account Desk clients
  → https://<team-host>            (Cloudflare edge TLS)
  → Cloudflare Tunnel (outbound-only QUIC/HTTP2 from VPS)
  → http://127.0.0.1:8787          (account-desk-server)
```

- No inbound 80/443 rule is required. The VPS initiates the tunnel outbound.
- TLS is terminated at Cloudflare; the origin only listens on loopback.
- The domain must be active in the Cloudflare account. ICP/compliance for mainland users still needs owner confirmation.
- SSE is streamed through the tunnel; no special buffering config is required.

## 1. Install cloudflared

```bash
sudo install -d -m 0755 /usr/share/keyrings
curl -fsSL https://pkg.cloudflare.com/cloudflare-main.gpg \
  | sudo gpg --dearmor -o /usr/share/keyrings/cloudflare-main.gpg
echo 'deb [signed-by=/usr/share/keyrings/cloudflare-main.gpg] https://pkg.cloudflare.com/cloudflared any main' \
  | sudo tee /etc/apt/sources.list.d/cloudflared.list
sudo apt-get update
sudo apt-get install -y cloudflared
cloudflared --version
```

## 2. Authorize and create a locally-managed tunnel

Run as root on the VPS:

```bash
cloudflared tunnel login
```

Open the printed URL in a browser, sign in to Cloudflare, and select the zone. This writes `/root/.cloudflared/cert.pem`.

```bash
cloudflared tunnel create account-desk
# note the tunnel UUID printed by the command
cloudflared tunnel route dns account-desk team.example.com
```

## 3. Configure the service

```bash
sudo install -d -m 0700 /etc/cloudflared
sudo cp /root/.cloudflared/<TUNNEL_UUID>.json /etc/cloudflared/
sudo chmod 600 /etc/cloudflared/<TUNNEL_UUID>.json
```

`/etc/cloudflared/config.yml`:

```yaml
tunnel: <TUNNEL_UUID>
credentials-file: /etc/cloudflared/<TUNNEL_UUID>.json
ingress:
  - hostname: team.example.com
    service: http://127.0.0.1:8787
  - service: http_status:404
```

Install the systemd service:

```bash
sudo cloudflared service install
sudo systemctl enable --now cloudflared
systemctl status cloudflared
```

## 4. Verify

```bash
curl -fsS https://team.example.com/healthz
curl -N https://team.example.com/v1/stream -H "Authorization: Bearer <token>"
```

Expected health response: `{"status":"ok","version":"0.1.0","protocolVersion":2}`.

## Token-mode alternative

If the tunnel is created in the Cloudflare Zero Trust dashboard instead:

1. Create a tunnel, choose the Debian connector.
2. Add a public hostname: `team.example.com` → `http://localhost:8787`.
3. Copy the connector token and install it on the VPS:

```bash
sudo cloudflared service install <TUNNEL_TOKEN>
sudo systemctl enable --now cloudflared
```

Do not commit the token or paste it into logs. Prefer the login flow above when possible.

## Operations

```bash
journalctl -u cloudflared -n 100 --no-pager
journalctl -u account-desk-server -n 100 --no-pager
systemctl restart cloudflared
```

- Keep `cloudflared` updated through apt.
- Keep the tunnel credentials in `/etc/cloudflared` root-only.
- The server keeps binding `127.0.0.1:8787`; do not bind it to `0.0.0.0`.
- If Cloudflare is unavailable, clients see connection errors; the local vault remains usable.
