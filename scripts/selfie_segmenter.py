#!/usr/bin/env python3
"""Turns MediaPipe's selfie segmenter into the ONNX file that src/voice/effects.rs loads.

    pip install numpy onnx tflite
    python3 scripts/selfie_segmenter.py selfie_segmenter_landscape.tflite out.onnx

Same weights and steps; only the layout changes, from NHWC to NCHW. The source and both
checksums are in THIRD_PARTY_NOTICES.txt.
"""
import struct
import sys

import numpy as np
import onnx
import tflite
from onnx import TensorProto, helper, numpy_helper

NAMES = {v: k for k, v in vars(tflite.BuiltinOperator).items() if isinstance(v, int)}
PLAIN = {"RELU": "Relu", "LOGISTIC": "Sigmoid", "ADD": "Add", "MUL": "Mul", "HARD_SWISH": "HardSwish"}


def options(op, kind):
    table = op.BuiltinOptions()
    out = kind()
    out.Init(table.Bytes, table.Pos)
    return out


def same_pads(size, kernel, stride):
    """TensorFlow's SAME puts the odd pixel at the end."""
    total = max((-(-size // stride) - 1) * stride + kernel - size, 0)
    return total // 2, total - total // 2


def main(source, target):
    model = tflite.Model.GetRootAs(open(source, "rb").read(), 0)
    graph = model.Subgraphs(0)
    shape = lambda i: graph.Tensors(i).ShapeAsNumpy().tolist()
    half, nodes, weights = {}, [], {}

    def constant(i, axes=None):
        tensor = graph.Tensors(half.get(i, i))
        kind = {tflite.TensorType.FLOAT16: np.float16, tflite.TensorType.FLOAT32: np.float32, tflite.TensorType.INT32: np.int32}[tensor.Type()]
        data = np.frombuffer(model.Buffers(tensor.Buffer()).DataAsNumpy().tobytes(), kind).reshape(shape(i))
        return data if axes is None else data.transpose(axes)

    def weight(i, axes=None):
        weights[f"w{i}"] = numpy_helper.from_array(np.ascontiguousarray(constant(i, axes)).astype(np.float32), f"w{i}")
        return f"w{i}"

    for at in range(graph.OperatorsLength()):
        op = graph.Operators(at)
        code = model.OperatorCodes(op.OpcodeIndex())
        name = NAMES[max(code.BuiltinCode(), code.DeprecatedBuiltinCode())]
        inputs, out = [int(i) for i in op.InputsAsNumpy()], int(op.OutputsAsNumpy()[0])
        add = lambda kind, sources, **attrs: nodes.append(helper.make_node(kind, sources, [f"t{out}"], **attrs))
        if name == "DEQUANTIZE":
            half[out] = inputs[0]
        elif name in ("CONV_2D", "DEPTHWISE_CONV_2D"):
            deep = name == "DEPTHWISE_CONV_2D"
            opts = options(op, tflite.DepthwiseConv2DOptions if deep else tflite.Conv2DOptions)
            assert opts.FusedActivationFunction() == 0 and opts.DilationHFactor() == opts.DilationWFactor() == 1
            _, height, width, _ = shape(inputs[0])
            _, kh, kw, channels = shape(inputs[1])
            strides = [opts.StrideH(), opts.StrideW()]
            same = same_pads if opts.Padding() == tflite.Padding.SAME else lambda *_: (0, 0)
            (top, bottom), (left, right) = same(height, kh, strides[0]), same(width, kw, strides[1])
            add("Conv", [f"t{inputs[0]}", weight(inputs[1], (3, 0, 1, 2) if deep else (0, 3, 1, 2)), weight(inputs[2])],
                kernel_shape=[kh, kw], strides=strides, pads=[top, left, bottom, right], group=channels if deep else 1)
        elif name == "MEAN":
            assert sorted(constant(inputs[1]).tolist()) == [1, 2]
            add("GlobalAveragePool", [f"t{inputs[0]}"])
        elif name == "RESIZE_BILINEAR":
            opts = options(op, tflite.ResizeBilinearOptions)
            assert not opts.AlignCorners()
            _, height, width, _ = shape(inputs[0])
            _, to_h, to_w, _ = shape(out)
            assert (to_h, to_w) == (height * 2, width * 2)
            weights["double"] = numpy_helper.from_array(np.array([1, 1, 2, 2], np.float32), "double")
            add("Resize", [f"t{inputs[0]}", "", "double"], mode="linear",
                coordinate_transformation_mode="half_pixel" if opts.HalfPixelCenters() else "asymmetric")
        elif name == "CUSTOM":
            assert code.CustomCode() == b"Convolution2DTransposeBias"
            # Padding, then the strides; a 2x2 kernel with stride 2 never overlaps.
            assert struct.unpack("<3i", op.CustomOptionsAsNumpy().tobytes())[1:] == (2, 2) and shape(inputs[1])[1:3] == [2, 2]
            add("ConvTranspose", [f"t{inputs[0]}", weight(inputs[1], (3, 0, 1, 2)), weight(inputs[2])], kernel_shape=[2, 2], strides=[2, 2])
        else:
            add(PLAIN[name], [f"t{i}" for i in inputs])

    def port(i, name):
        for node in nodes:
            node.input[:] = [name if n == f"t{i}" else n for n in node.input]
            node.output[:] = [name if n == f"t{i}" else n for n in node.output]
        _, height, width, channels = shape(i)
        return helper.make_tensor_value_info(name, TensorProto.FLOAT, [1, channels, height, width])

    ports = port(int(graph.Inputs(0)), "picture"), port(int(graph.Outputs(0)), "person")
    made = helper.make_model(helper.make_graph(nodes, "selfie_segmenter_landscape", [ports[0]], [ports[1]], list(weights.values())),
                             opset_imports=[helper.make_opsetid("", 14)], ir_version=8, producer_name="runecord")
    onnx.checker.check_model(made, full_check=True)
    open(target, "wb").write(made.SerializeToString())


main(*sys.argv[1:])
