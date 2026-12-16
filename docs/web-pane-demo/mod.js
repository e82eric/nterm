// A module script: fetched with CORS, which a page of an opaque origin
// passes only because the window answers every file with an allow header.
import { said } from "./lib/said.js";

const tr = document.createElement("tr");
tr.innerHTML = '<td class="mark good">as wanted</td><td>Its own files: a module that imports another</td><td class="detail"></td>';
tr.lastChild.textContent = said;
document.querySelector("#checks tbody").prepend(tr);
