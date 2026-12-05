"""Keep benchmark helper processes and Claude Code on a local Anthropic fixture."""

from ipaddress import ip_address
from urllib.parse import urlsplit


def mock_env(environ, config):
    base = environ.get("TOHRU_ANTHROPIC_TEST_BASE", "http://127.0.0.1:1")
    try:
        parsed = urlsplit(base)
        address = ip_address(parsed.hostname or "")
        port = parsed.port
        if (parsed.scheme != "http" or not address.is_loopback or not port
                or parsed.path not in ("", "/") or parsed.query or parsed.fragment
                or parsed.username is not None):
            raise ValueError()
    except ValueError:
        raise SystemExit("TOHRU_ANTHROPIC_TEST_BASE must point to a numeric HTTP loopback address and port")
    host = f"[{address}]" if address.version == 6 else str(address)
    base = f"http://{host}:{port}"
    env = {key: value for key, value in environ.items()
           if not key.startswith(("ANTHROPIC_", "CLAUDE_CODE_USE_"))
           and key != "CLAUDE_CODE_OAUTH_TOKEN"}
    env.update(TOHRU_ANTHROPIC_TEST_BASE=base, ANTHROPIC_BASE_URL=base,
               ANTHROPIC_API_KEY="test-key", CLAUDE_CONFIG_DIR=str(config),
               NO_PROXY=str(address), no_proxy=str(address))
    return env
