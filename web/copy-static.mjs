// Copies the static files from public/ next to the compiled JavaScript.
import { cpSync } from "node:fs";

cpSync("public", "dist", { recursive: true });
console.log("copied public/ -> dist/");
