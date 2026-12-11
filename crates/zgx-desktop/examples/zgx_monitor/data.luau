-- What the host samples, as the views read it: every live process in the
-- sidebar's order, and the last minute of each process a panel shows.
local state = require("./state")

export type Proc = { pid: number, ppid: number?, name: string, label: string?, cpu: number, gpu: number, mem: number, smooth: number }
-- A process with others under it, as the Attach menu offers it.
export type App = { name: string, count: number, mem: number }
-- The attached tree's totals (or all processes when unattached).
export type Scope = {
	count: number,
	cpu: number,
	gpu: number,
	mem: number,
	excluded_self: boolean,
	self_name: string?,
	self_cpu: number,
	self_gpu: number,
}
export type Series = { number }
-- A process's last minute, oldest sample first.
export type History = { name: string, label: string?, cpu: Series, gpu: Series, mem: Series }
export type Summary = { count: number?, cpu: number?, gpu: number? }

type OverallSample = {
	base_cpu: number,
	base_gpu: number,
	base_mem: number,
	self_cpu: number,
	self_gpu: number,
	self_mem: number,
}

-- Every live process, each sample (the host writes it).
local procs = ui.shared("procs", {} :: { Proc })
-- The processes the panels show: the host publishes their histories.
local watch = ui.shared("watch", {} :: { number })
-- What apps count of their own, each sample (the host writes it).
local counts = ui.shared("counts", {} :: { { owner: number, label: string, count: number } })

local M = {}

-- Sentinel pid for the aggregated Overall view (never a real OS pid).
M.OVERALL = -1

-- The whole machine: how many processes, their CPU, the GPU's own load.
M.summary = ui.shared("summary", {} :: Summary)

-- The sidebar's rows in order, and every live process by pid. Plain tables
-- rather than state: the rows read them many times a sample, and follow
-- `version`, one number, instead of each copying the whole list.
M.rows = {} :: { Proc }
M.by_pid = {} :: { [number]: Proc }
M.version = ui.state("version", 0)
M.count = ui.state("count", 0)
M.scope = ui.state("scope", {
	count = 0,
	cpu = 0,
	gpu = 0,
	mem = 0,
	excluded_self = false,
	self_name = nil,
	self_cpu = 0,
	self_gpu = 0,
} :: Scope)
-- Aggregated last minute across all included processes in the active scope.
M.overall_history = ui.state("overall_history", nil :: History?)
-- What the apps in view count of their own, as the footer shows it: "Tabs 12 · Agent tabs 1".
M.counted = ui.state("counted", "")

function M.is_overall(pid: number?): boolean
	return pid == M.OVERALL
end

function M.is_self(pid: number?): boolean
	return pid ~= nil and state.self_pid ~= nil and pid == state.self_pid
end

function M.is_excluded(pid: number?): boolean
	return M.is_self(pid) and state.exclude_self:get()
end

-- A process's last minute, published by the host while `watch` names it
-- (or aggregated here for the Overall view).
function M.history(pid: number): State<History?>
	if pid == M.OVERALL then
		return M.overall_history
	end
	return ui.shared(`history:{pid}`, nil :: History?)
end

-- The live process `pid`, following each sample.
function M.proc(pid: number?): Proc?
	M.version:get()
	return if pid then M.by_pid[pid] else nil
end

-- Keyboard browsing holds the order for a few samples, so ↑ and ↓ walk a
-- list that stays put.
local held = 0
function M.hold()
	held = 6
end

local function order(sort: state.Sort): (Proc, Proc) -> boolean
	if sort == "name" then
		return function(a, b)
			local x, y = string.lower(a.label or a.name), string.lower(b.label or b.name)
			if x ~= y then
				return x < y
			end
			return a.pid < b.pid
		end
	end
	local key = if sort == "gpu" then "gpu" elseif sort == "memory" then "mem" else "smooth"
	return function(a, b)
		local x, y = (a :: any)[key], (b :: any)[key]
		if x ~= y then
			return x > y
		end
		if a.mem ~= b.mem then
			return a.mem > b.mem
		end
		return a.pid < b.pid
	end
end

-- The processes named `name` and everything under them. Attached to by pid
-- (`--attach-pid`), only that process's tree: another copy of the app (an
-- installed Ask beside a development one) shares its name, and its processes
-- would count as the attached app's.
local function tree_of(list: { Proc }, by_pid: { [number]: Proc }, name: string): { [number]: boolean }
	local inside: { [number]: boolean } = {}
	local root = state.attach_pid
	if not (root and name == state.attach_name and by_pid[root] and by_pid[root].name == name) then
		root = nil
	end
	local function walk(p: Proc): boolean
		local known = inside[p.pid]
		if known ~= nil then
			return known
		end
		inside[p.pid] = false
		local parent = by_pid[p.ppid or 0]
		local within = (if root then p.pid == root else p.name == name) or (parent ~= nil and walk(parent))
		inside[p.pid] = within
		return within
	end
	for _, p in list do
		walk(p)
	end
	return inside
end

-- What the Attach menu offers: names with processes under them, the largest
-- twelve by the memory of their trees.
function M.apps(): { App }
	local list = procs:peek()
	local by_pid: { [number]: Proc } = {}
	for _, p in list do
		by_pid[p.pid] = p
	end
	local trees: { [number]: App } = {}
	local exclude_self = state.exclude_self:peek()
	for _, p in list do
		if exclude_self and p.pid == state.self_pid then
			continue
		end
		local parent = by_pid[p.ppid or 0]
		-- Parent links are cached per process lifetime, so a reused PID can close a loop: walk each ancestor once.
		local seen: { [number]: boolean } = { [p.pid] = true }
		while parent and parent.pid > 1 and not seen[parent.pid] do
			seen[parent.pid] = true
			local tree = trees[parent.pid]
			if not tree then
				tree = { name = parent.name, count = 1, mem = parent.mem }
				trees[parent.pid] = tree
			end
			tree.count += 1
			tree.mem += p.mem
			parent = by_pid[parent.ppid or 0]
		end
	end
	local by_name: { [string]: App } = {}
	local apps: { App } = {}
	for _, tree in trees do
		local app = by_name[tree.name]
		if app then
			app.count += tree.count
			app.mem += tree.mem
		else
			by_name[tree.name] = tree
			table.insert(apps, tree)
		end
	end
	table.sort(apps, function(a, b)
		if a.mem ~= b.mem then
			return a.mem > b.mem
		end
		return a.name < b.name
	end)
	return { table.unpack(apps, 1, math.min(#apps, 12)) }
end

-- The rows, each sample and as the filter or sort changes. While the
-- pointer is on the list (or something is dragged from it, or the keys
-- browse it) a sample keeps the rows where they are: exited ones go, new
-- ones join the end. A change of filter or sort always sorts.
local last_filter: string? = nil
local sample_seq = 0
local last_sample_seq = -1
local last_attached: string? = nil
local last_exclude_self: boolean? = nil
local overall_watched = false
local overall_samples: { OverallSample } = {}

ui.effect(function()
	procs:get()
	sample_seq += 1
end)

local function publish_overall(exclude_self: boolean)
	local cpu: Series = {}
	local gpu: Series = {}
	local mem: Series = {}
	for i, s in overall_samples do
		if exclude_self then
			cpu[i] = s.base_cpu
			gpu[i] = s.base_gpu
			mem[i] = s.base_mem
		else
			cpu[i] = s.base_cpu + s.self_cpu
			gpu[i] = s.base_gpu + s.self_gpu
			mem[i] = s.base_mem + s.self_mem
		end
	end
	M.overall_history:set {
		name = "Overall",
		label = nil,
		cpu = cpu,
		gpu = gpu,
		mem = mem,
	}
end

ui.effect(function()
	local list = procs:get()
	local needle = string.lower(state.query:get()):match("^%s*(.-)%s*$") or ""
	local sort = state.sort:get()
	local attached = state.attached:get()
	local exclude_self = state.exclude_self:get()
	local filter = `{sort}\n{needle}\n{attached}`
	local steady = filter == last_filter
	last_filter = filter
	local by_pid: { [number]: Proc } = {}
	local matches: { Proc } = {}
	for _, p in list do
		by_pid[p.pid] = p
	end
	local inside = if attached ~= "" then tree_of(list, by_pid, attached) else nil
	local base_count, base_cpu, base_gpu, base_mem = 0, 0, 0, 0
	local self_in_scope: Proc? = nil
	for _, p in list do
		if inside and not inside[p.pid] then
			continue
		end
		if state.self_pid ~= nil and p.pid == state.self_pid then
			self_in_scope = p
		else
			base_count += 1
			base_cpu += p.cpu
			base_gpu += p.gpu
			base_mem += p.mem
		end
		if
			needle == ""
			or string.find(string.lower(p.name), needle, 1, true) ~= nil
			or (p.label ~= nil and string.find(string.lower(p.label), needle, 1, true) ~= nil)
			or string.sub(tostring(p.pid), 1, #needle) == needle
		then
			table.insert(matches, p)
		end
	end
	local excluded_self = exclude_self and self_in_scope ~= nil
	local self_cpu = if self_in_scope then self_in_scope.cpu else 0
	local self_gpu = if self_in_scope then self_in_scope.gpu else 0
	local self_mem = if self_in_scope then self_in_scope.mem else 0
	local scope: Scope = {
		count = base_count + if not exclude_self and self_in_scope then 1 else 0,
		cpu = base_cpu + if not exclude_self then self_cpu else 0,
		gpu = base_gpu + if not exclude_self then self_gpu else 0,
		mem = base_mem + if not exclude_self then self_mem else 0,
		excluded_self = excluded_self,
		self_name = if self_in_scope then self_in_scope.label or self_in_scope.name else nil,
		self_cpu = self_cpu,
		self_gpu = self_gpu,
	}
	M.scope:set(scope)

	local scope_changed = last_attached ~= nil and attached ~= last_attached
	local sample_changed = sample_seq ~= last_sample_seq
	local exclude_changed = last_exclude_self ~= nil and exclude_self ~= last_exclude_self
	last_attached = attached
	last_sample_seq = sample_seq
	last_exclude_self = exclude_self
	if scope_changed then
		table.clear(overall_samples)
	end
	if (sample_changed or scope_changed) and #list > 0 then
		if #overall_samples >= state.capacity then
			table.remove(overall_samples, 1)
		end
		table.insert(overall_samples, {
			base_cpu = base_cpu,
			base_gpu = base_gpu,
			base_mem = base_mem,
			self_cpu = self_cpu,
			self_gpu = self_gpu,
			self_mem = self_mem,
		})
		if overall_watched then
			publish_overall(exclude_self)
		end
	elseif exclude_changed and overall_watched and #overall_samples > 0 then
		publish_overall(exclude_self)
	end
	local totals: { [string]: number } = {}
	local labels: { string } = {}
	for _, c in counts:get() do
		if inside and not inside[c.owner] then
			continue
		end
		if not totals[c.label] then
			table.insert(labels, c.label)
		end
		totals[c.label] = (totals[c.label] or 0) + c.count
	end
	local parts: { string } = {}
	for _, label in labels do
		table.insert(parts, `{label} {totals[label]}`)
	end
	M.counted:set(table.concat(parts, " · "))
	if held > 0 then
		held -= 1
	end
	local hold = steady and (state.list_hover:peek() or (state.dragging:peek()).kind ~= nil or held > 0)
	local rows: { Proc } = {}
	if hold then
		local present: { [number]: Proc } = {}
		for _, p in matches do
			present[p.pid] = p
		end
		for _, old in M.rows do
			local p = present[old.pid]
			if p then
				table.insert(rows, p)
				present[old.pid] = nil
			end
		end
		for _, p in matches do
			if present[p.pid] then
				table.insert(rows, p)
			end
		end
	else
		table.sort(matches, order(sort))
		-- The process the monitor launched or is attached to leads.
		for i, p in matches do
			if (p.pid == state.launched or p.name == attached) and i > 1 then
				table.remove(matches, i)
				table.insert(matches, 1, p)
				break
			end
		end
		rows = matches
	end
	M.rows, M.by_pid = rows, by_pid
	M.count:set(#rows)
	M.version:set(M.version:peek() + 1)
end)

-- The host keeps publishing the histories of the processes the panels show
-- (and Overall's history is published on demand while watched).
ui.effect(function()
	local seen: { [number]: boolean } = {}
	local list: { number } = {}
	local wants_overall = false
	for _, pid in state.pids:get() do
		if pid == M.OVERALL then
			wants_overall = true
		elseif not seen[pid] then
			seen[pid] = true
			table.insert(list, pid)
		end
	end
	-- A process dragged over a panel's edge previews in a panel of its own.
	local d = state.drop:get()
	if d.pid == M.OVERALL then
		wants_overall = true
	elseif d.pid and not seen[d.pid] then
		table.insert(list, d.pid)
	end
	if wants_overall and not overall_watched and #overall_samples > 0 then
		publish_overall(state.exclude_self:peek())
	end
	overall_watched = wants_overall
	table.sort(list)
	watch:set(list)
end)

-- A process's name, live or (from its history) exited.
function M.name_of(pid: number?): string
	if not pid then
		return ""
	end
	if pid == M.OVERALL then
		return "Overall"
	end
	local p = M.proc(pid)
	if p then
		return p.label or p.name
	end
	local h = M.history(pid):get()
	return if h then h.label or h.name else `pid {pid}`
end

return M
