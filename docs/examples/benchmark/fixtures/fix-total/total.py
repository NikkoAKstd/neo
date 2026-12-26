def total(prices, discount_percent):
    """The sum of the prices, minus the discount."""
    subtotal = sum(prices)
    return subtotal - discount_percent
