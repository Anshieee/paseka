"""The C4G client's error classes against the vendored C4G's `ErrorClass` enum."""
import pytest

from fake_gateway import C4G
from hive import c4g

ENUM = tuple(C4G['components']['schemas']['ErrorClass']['enum'])


def test_vendored_classes_are_the_c4g_enum_in_order():
    assert c4g.ERROR_CLASSES == ENUM


@pytest.mark.parametrize('cls', ENUM)
def test_an_error_of_a_known_class_is_that_failure(cls):
    failure = c4g.failure({'class': cls, 'retryable': False, 'message': 'synthetic'})
    assert failure == c4g.Failure(cls, False, 'synthetic')


def test_an_error_of_an_unknown_class_is_a_protocol_failure():
    failure = c4g.failure({'class': 'synthetic_class', 'retryable': False})
    assert (failure.cls, failure.retryable) == (c4g.TRANSPORT_CLASS, True)
    assert failure.message.startswith('protocol: not a C4G Error')
