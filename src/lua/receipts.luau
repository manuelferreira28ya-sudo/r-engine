--!nocheck
-- Loaded in the services.luau chunk. Studio 0.750 Play (server and client) measured by registering
-- and disconnecting handlers only. DeliverReceipt belongs to the offline harness, never to a game.
do
	local Registrations, Lifetime
	local function Binding(Kind)
		Registrations = Registrations or {}
		local Group = Registrations[Kind]
		if not Group then
			Group = { Products = {} }
			Registrations[Kind] = Group
		end
		-- An RBXScriptConnection can be disconnected explicitly or by its script stopping.
		-- Free the whole filter together so disconnected entries never reserve a product.
		for Product, Entry in Group.Products do
			if not Entry.Connection.Connected then Group.Products[Product] = nil end
		end
		if Group.Default and not Group.Default.Connection.Connected then Group.Default = nil end
		return Group
	end

	local function ProductKey(Value)
		local Key, Problem = R.Int64Argument(Value, 1)
		if not Key then error(Problem, 0) end
		return Key
	end

	Method("MarketplaceService", "BindReceiptHandler", function(_, Kind, Handler, Filter)
		if R.Side ~= "server" then error("BindReceiptHandler can only be called from the server", 0) end
		Kind = CastEnum("ReceiptType", Kind, 1)
		local Group = Binding(Kind)
		local Products
		if Filter and rawlen(Filter) > 0 then
			if Kind ~= Enum.ReceiptType.DeveloperProduct then
				error("BindReceiptHandler: filters are not supported for RobuxTransfer receipt types", 0)
			end
			-- Validate the entire set before changing it, including duplicates in a single filter.
			Products = {}
			for Index = 1, rawlen(Filter) do
				local Id = ProductKey(rawget(Filter, Index))
				if Group.Products[Id] then
					error("BindReceiptHandler: a handler is already registered for this ReceiptType and ProductId", 0)
				end
				Products[Id] = true
			end
		elseif Group.Default then
			error("BindReceiptHandler: a catch-all handler is already registered for this ReceiptType", 0)
		end

		-- The signal keeps the callback alive and supplies a real connection owned by this script.
		-- The registry's weak reference lets Disconnect release the callback even without a later delivery.
		Lifetime = Lifetime or R.NewSignal("ReceiptHandler")
		local Callable = { Handler, coroutine.running() }
		local function Listener()
			return Callable
		end
		local Connection = Lifetime:Connect(Listener)
		local Entry = { Connection = Connection, Slot = setmetatable({ Callable }, { __mode = "v" }) }
		if Products then
			for Id in Products do Group.Products[Id] = Entry end
		else
			Group.Default = Entry
		end
		return Connection
	end)

	if R.Side == "server" then
		local function Execute(Handler, Attempt)
			Attempt.Ok, Attempt.Result = pcall(Handler, Attempt.Receipt)
		end

		local function Dispatch(Kind, Receipt)
			local Group = Binding(Kind)
			local Product = Kind == Enum.ReceiptType.DeveloperProduct
			local Entry = if Product then Group.Products[ProductKey(Receipt.ProductId)] else nil
			Entry = Entry or Group.Default
			local Handler, Owner, Legacy
			if Entry then
				local Callable = Entry.Slot[1]
				if not Callable then return Enum.ReceiptDecision.NotProcessedYet end
				Handler, Owner = Callable[1], Callable[2]
			elseif Product then
				Handler = R.GetCallback(game:GetService("MarketplaceService"), "ProcessReceipt")
				if not Handler then return Enum.ReceiptDecision.NotProcessedYet end
				Legacy = true
				Owner = R.CallbackRegistrar(Handler) or coroutine.running()
			else
				return Enum.ReceiptDecision.NotProcessedYet
			end
			local Attempt = { Receipt = table.clone(Receipt) }
			local Done, Thread = R.RunAs(Owner, Execute, Handler, Attempt)
			if not Done then
				while Attempt.Ok == nil and R.CanResume(Thread) do task.wait() end
			end
			if Attempt.Ok == nil then error("Receipt handler stopped before returning a decision", 0) end
			if not Attempt.Ok then error(Attempt.Result, 0) end
			local Decision = Attempt.Result
			if Legacy then
				if Decision == Enum.ProductPurchaseDecision.PurchaseGranted then return Enum.ReceiptDecision.Processed end
				if Decision == Enum.ProductPurchaseDecision.NotProcessedYet then return Enum.ReceiptDecision.NotProcessedYet end
				error("ProcessReceipt must return an Enum.ProductPurchaseDecision", 0)
			end
			if typeof(Decision) ~= "EnumItem" or Decision.EnumType ~= Enum.ReceiptDecision then
				error("Receipt handler must return an Enum.ReceiptDecision", 0)
			end
			return Decision
		end

		function R.DeliverReceipt(Kind, Receipt)
			Kind = CastEnum("ReceiptType", Kind, 1)
			if type(Receipt) ~= "table" then error("DeliverReceipt expects a receipt table", 2) end
			R.PendingReceipts = (R.PendingReceipts or 0) + 1
			local Ok, Decision = pcall(Dispatch, Kind, Receipt)
			R.PendingReceipts -= 1
			if not Ok then error(Decision, 2) end
			return Decision
		end
	end
end
