import ast
import math
import operator

_BINARY_OPS = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
    ast.FloorDiv: operator.floordiv,
    ast.Mod: operator.mod,
}
_UNARY_OPS = {ast.UAdd: operator.pos, ast.USub: operator.neg}
_ALLOWED_CONSTANTS = {"pi": math.pi, "e": math.e, "tau": math.tau}
_ALLOWED_FUNCS = {
    "abs": abs,
    "round": round,
    "min": min,
    "max": max,
    "sqrt": math.sqrt,
    "sin": math.sin,
    "cos": math.cos,
    "tan": math.tan,
    "log": math.log,
    "log10": math.log10,
    "exp": math.exp,
    "floor": math.floor,
    "ceil": math.ceil,
}
_MAX_EXPONENT = 1000.0
_MAX_EXPR_LEN = 256


class CalculatorTool:
    """Safe AST-based calculator tool for NEXUS agents (zero eval)."""

    def _eval_node(self, node: ast.AST) -> float:
        if isinstance(node, ast.Expression):
            return self._eval_node(node.body)
        if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)) and not isinstance(node.value, bool):
            return float(node.value)
        if isinstance(node, ast.Name) and node.id in _ALLOWED_CONSTANTS:
            return _ALLOWED_CONSTANTS[node.id]
        if isinstance(node, ast.UnaryOp) and type(node.op) in _UNARY_OPS:
            return _UNARY_OPS[type(node.op)](self._eval_node(node.operand))
        if isinstance(node, ast.BinOp):
            left = self._eval_node(node.left)
            right = self._eval_node(node.right)
            if isinstance(node.op, ast.Pow):
                if abs(right) > _MAX_EXPONENT:
                    raise ValueError("Exponent exceeds safe limit")
                return float(left**right)
            op_fn = _BINARY_OPS.get(type(node.op))
            if op_fn is None:
                raise ValueError(f"Unsupported operator: {type(node.op).__name__}")
            return float(op_fn(left, right))
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and not node.keywords:
            fn = _ALLOWED_FUNCS.get(node.func.id)
            if fn is None:
                raise ValueError(f"Unsupported function: {node.func.id}")
            args = [self._eval_node(a) for a in node.args]
            return float(fn(*args))
        raise ValueError(f"Unsupported expression syntax: {type(node).__name__}")

    def calculate(self, expression: str) -> str:
        """Evaluate a mathematical expression safely without eval()."""
        if not isinstance(expression, str) or len(expression) > _MAX_EXPR_LEN:
            return "Error: Unsafe expression"
        try:
            tree = ast.parse(expression.strip(), mode="eval")
            value = self._eval_node(tree)
            if value.is_integer():
                return str(int(value))
            return str(value)
        except Exception as e:
            return f"Error: {e!s}"


if __name__ == "__main__":
    calc = CalculatorTool()
    print(calc.calculate("2 + 2"))
    print(calc.calculate("sqrt(16) * pi"))
    print(calc.calculate("import os; os.system('ls')"))  # Should fail
