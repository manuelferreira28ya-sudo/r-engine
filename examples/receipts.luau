return function(context)
	local marketplace = game:GetService("MarketplaceService")
	local product = Enum.ReceiptType.DeveloperProduct
	local decision = Enum.ReceiptDecision
	local receipt = { PurchaseId = "example", ProductId = 19, PlayerId = 101 }
	local attempts = 0

	local connection = marketplace:BindReceiptHandler(product, function(data)
		assert(data.PurchaseId == receipt.PurchaseId)
		attempts += 1
		task.wait()
		return if attempts == 1 then decision.NotProcessedYet else decision.Processed
	end, { receipt.ProductId })

	assert(context.DeliverReceipt(product, receipt) == decision.NotProcessedYet)
	assert(context.DeliverReceipt(product, receipt) == decision.Processed)
	connection:Disconnect()
	assert(context.DeliverReceipt(product, receipt) == decision.NotProcessedYet)
	assert(attempts == 2)
	print("Receipt retry and disconnect passed")
end
