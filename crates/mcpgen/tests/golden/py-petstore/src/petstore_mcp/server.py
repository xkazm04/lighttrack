"""Rendered from mcp/plan.json by `lt mcp new`. Tools register in plan order, which is the order
tools/list answers in."""

from mcp.server import MCPServer
from mcp.server.auth.provider import TokenVerifier
from mcp.server.auth.settings import AuthSettings

from .config import SERVER
from .telemetry import Capture
from .tools import petstore_find_pets
from .tools import petstore_add_pet
from .tools import petstore_get_pet_by_id
from .tools import petstore_update_pet
from .tools import petstore_delete_pet
from .tools import petstore_get_inventory
from .tools import petstore_place_order
from .tools import petstore_get_order_by_id
from .validation import StrictArguments

TOOLS = [
    petstore_find_pets.TOOL,
    petstore_add_pet.TOOL,
    petstore_get_pet_by_id.TOOL,
    petstore_update_pet.TOOL,
    petstore_delete_pet.TOOL,
    petstore_get_inventory.TOOL,
    petstore_place_order.TOOL,
    petstore_get_order_by_id.TOOL,
]


def create_server(
    *, token_verifier: TokenVerifier | None = None, auth: AuthSettings | None = None
) -> MCPServer:
    # `token_verifier` and `auth` are the HTTP entry's (http/app.py); stdio passes neither.
    # The SDK records one span per request (its OpenTelemetry middleware is on by default); it
    # goes nowhere until telemetry.py registers an exporter. These middlewares run inside that
    # span: arguments are checked first, so a rejected call is never captured.
    return MCPServer(
        SERVER["name"],
        title=SERVER.get("title"),
        version=SERVER["version"],
        tools=list(TOOLS),
        middleware=[StrictArguments(TOOLS), Capture()],
        token_verifier=token_verifier,
        auth=auth,
    )
