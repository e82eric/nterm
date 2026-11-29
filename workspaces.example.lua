-- Launch with --lua-config=workspaces.example.lua.
-- Each native window gets an independent set of workspaces.
local keys = nterm.workspace_keys("CTRL|ALT")
keys[#keys + 1] = {key="n",mods="CTRL|SHIFT",action="NewWindow"}
keys[#keys + 1] = {key="e",mods="CTRL|SHIFT",action="ToggleFloatingPane"}

return {
  keys = keys,
  workspaces = {
    inner_gap = 10, outer_gap = 10, padding = 4,
    corner_radius = 8, border_width = 1.5,
    shadow_size = 10, shadow_opacity = 0.3, shadow_offset = {0, 2},
  },
  actions = {
    -- Run it from the command palette, or bind a key to "SetUpWindow".
    SetUpWindow = {
      label = "Set up this window",
      action = function(app)
        local first = app:get_workspace()
        app:create_pane {workspace=first.id}
        -- A workspace that had to be made appears, with one terminal pane,
        -- once its daemon has made it: `servers` is nil until then, and is
        -- the workspace when it was there already.
        local servers = app:ensure_workspace {index=2, layout="deck"}
        -- command is a command-line string; cwd is an optional directory.
        -- if servers then
        --   app:create_pane {workspace=servers.id, command="pwsh.exe -NoLogo", cwd="C:/src"}
        -- end
        app:select_workspace(first.id)
      end,
    },
  },
}
