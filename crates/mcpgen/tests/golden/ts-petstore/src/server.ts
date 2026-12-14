// Rendered from mcp/plan.json by `lt mcp new`. Tools register in plan order, which is the order
// tools/list answers in.

import { McpServer } from "@modelcontextprotocol/server";

import { SERVER } from "./config.js";
import * as petstore_find_pets from "./tools/petstore_find_pets.js";
import * as petstore_add_pet from "./tools/petstore_add_pet.js";
import * as petstore_get_pet_by_id from "./tools/petstore_get_pet_by_id.js";
import * as petstore_update_pet from "./tools/petstore_update_pet.js";
import * as petstore_delete_pet from "./tools/petstore_delete_pet.js";
import * as petstore_get_inventory from "./tools/petstore_get_inventory.js";
import * as petstore_place_order from "./tools/petstore_place_order.js";
import * as petstore_get_order_by_id from "./tools/petstore_get_order_by_id.js";

export const TOOLS = [
  petstore_find_pets,
  petstore_add_pet,
  petstore_get_pet_by_id,
  petstore_update_pet,
  petstore_delete_pet,
  petstore_get_inventory,
  petstore_place_order,
  petstore_get_order_by_id,
] as const;

export function createServer(): McpServer {
  // openTelemetry: the SDK records one span per request (a SERVER span per tools/call); it
  // goes nowhere until telemetry.ts registers an exporter.
  const server = new McpServer({ ...SERVER }, { openTelemetry: true });
  for (const tool of TOOLS) tool.register(server);
  return server;
}
